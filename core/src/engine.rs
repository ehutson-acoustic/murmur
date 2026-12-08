//! The engine behind the app: one per process. It owns the config, the loaded
//! whisper model, the recording in progress and the history, and reports what
//! happens through one event callback.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use serde::Serialize;

use crate::audio::{self, Recording, WHISPER_RATE};
use crate::config::Config;
use crate::history::{Entry, History};
use crate::paste::Selection;
use crate::preview::Preview;
use crate::stt::Transcriber;
use crate::{cleanup, log, models, paste, replace, tidy};

/// Recordings shorter than this are treated as an accidental tap.
const MIN_RECORDING_SECS: f32 = 0.3;
/// Below this RMS level the recording is treated as silence.
const SILENCE_RMS: f32 = 0.002;
/// A recording is ended automatically after this long, as if the key had been
/// released, so a missed key-up cannot leave the microphone open forever.
const MAX_RECORDING: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Loading,
    Idle,
    Recording,
    Transcribing,
    Cleaning,
    /// Claude is working on a voice command.
    Thinking,
    NoModel,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    State {
        state: State,
    },
    Level {
        level: f32,
    },
    /// Live preview of the words recognised so far while recording; empty clears
    /// it. For display only: never stored, logged, cleaned up or pasted.
    Partial {
        text: String,
    },
    Dictation {
        entry: Entry,
    },
    /// A re-clean of an existing entry finished: `entry` is the updated entry, or
    /// None if it failed or the entry is gone (a notice explains). Not a new dictation.
    Recleaned {
        id: u64,
        entry: Option<Entry>,
    },
    /// Something the user should see. `detail` is for the log and tooltips.
    Notice {
        message: String,
    },
    Download {
        name: String,
        received: u64,
        total: u64,
        done: bool,
        error: Option<String>,
    },
}

type Sink = Box<dyn Fn(&Event) + Send + Sync>;

/// A stopped recording waiting its turn to be transcribed and pasted.
struct Job {
    rec: Recording,
    held: f32,
    app: String,
    /// A voice command rather than a dictation.
    command: bool,
}

pub struct Engine {
    cfg: Mutex<Config>,
    model: Mutex<Option<(PathBuf, Arc<Transcriber>)>>,
    recording: Mutex<Option<(Recording, Instant, String)>>,
    /// The recording in progress is a voice command. Changed only together with
    /// `recording`, under its lock.
    command_recording: AtomicBool,
    /// The live preview of the current recording, if enabled. Locked after `recording`.
    preview: Mutex<Option<Preview>>,
    history: Mutex<History>,
    /// Dictations queued or being processed. They run one at a time, in order.
    busy: AtomicUsize,
    jobs: mpsc::Sender<Job>,
    loading: AtomicUsize,
    sink: Sink,
}

static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();

pub fn get() -> Option<&'static Arc<Engine>> {
    ENGINE.get()
}

/// Creates the engine and starts loading the model. Only the first call has effect.
pub fn start(sink: Sink) -> Result<&'static Arc<Engine>> {
    if let Some(e) = ENGINE.get() {
        return Ok(e);
    }
    let cfg = Config::load()?;
    let (jobs, queue) = mpsc::channel::<Job>();
    let engine = Arc::new(Engine {
        cfg: Mutex::new(cfg),
        model: Mutex::new(None),
        recording: Mutex::new(None),
        command_recording: AtomicBool::new(false),
        preview: Mutex::new(None),
        history: Mutex::new(History::load()),
        busy: AtomicUsize::new(0),
        jobs,
        loading: AtomicUsize::new(0),
        sink,
    });
    // Weak, so a losing duplicate engine drops its sender and the worker exits.
    let weak = Arc::downgrade(&engine);
    std::thread::Builder::new()
        .name("murmur-dictations".into())
        .spawn(move || worker(weak, queue))?;
    let engine = ENGINE.get_or_init(|| engine);
    log!("murmur-core {} started", env!("CARGO_PKG_VERSION"));
    engine.clone().load_model();
    Ok(engine)
}

/// Runs queued dictations one at a time so they paste in the order they were spoken.
fn worker(engine: Weak<Engine>, queue: mpsc::Receiver<Job>) {
    for job in queue {
        let Some(me) = engine.upgrade() else { return };
        // A panic in one dictation must not kill the queue or leave the app busy.
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.run_job(job)));
        if run.is_err() {
            me.notice("Something went wrong while processing a dictation.");
        }
        me.busy.fetch_sub(1, Ordering::SeqCst);
        me.settle();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Engine {
    fn emit(&self, event: Event) {
        (self.sink)(&event);
    }

    fn notice(&self, message: impl Into<String>) {
        let message = message.into();
        log!("{message}");
        self.emit(Event::Notice { message });
    }

    pub fn config(&self) -> Config {
        self.cfg.lock().unwrap().clone()
    }

    /// Reports a processing step, unless a newer recording is in progress: the app
    /// must keep showing (and keep Escape armed for) the recording.
    fn emit_progress(&self, state: State) {
        if self.recording.lock().unwrap().is_none() {
            self.emit(Event::State { state });
        }
    }

    /// The state the app should show when nothing is happening.
    fn resting_state(&self) -> State {
        if self.loading.load(Ordering::SeqCst) > 0 {
            State::Loading
        } else if self.model.lock().unwrap().is_none() {
            State::NoModel
        } else {
            State::Idle
        }
    }

    fn settle(&self) {
        if self.busy.load(Ordering::SeqCst) == 0 && self.recording.lock().unwrap().is_none() {
            self.emit(Event::State {
                state: self.resting_state(),
            });
        }
    }

    /// Loads the configured model on a background thread, if it isn't loaded yet.
    fn load_model(self: Arc<Self>) {
        let path = self.cfg.lock().unwrap().model.clone();
        if self
            .model
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(p, _)| *p == path)
        {
            return;
        }
        if !path.exists() {
            *self.model.lock().unwrap() = None;
            log!("no model at {}", path.display());
            self.settle();
            return;
        }
        self.loading.fetch_add(1, Ordering::SeqCst);
        self.emit(Event::State {
            state: State::Loading,
        });
        std::thread::spawn(move || {
            let t = Instant::now();
            let result = Transcriber::load(&path);
            // A newer config may have picked another model meanwhile.
            let wanted = self.cfg.lock().unwrap().model == path;
            match result {
                Ok(t2) if wanted => {
                    *self.model.lock().unwrap() = Some((path.clone(), Arc::new(t2)));
                    log!(
                        "loaded {} in {:.1}s",
                        path.display(),
                        t.elapsed().as_secs_f32()
                    );
                }
                Ok(_) => {}
                Err(e) => self.notice(format!("Could not load the model: {e:#}")),
            }
            self.loading.fetch_sub(1, Ordering::SeqCst);
            self.settle();
        });
    }

    /// Saves new settings and applies them (a model change reloads in the background).
    pub fn set_config(self: &Arc<Self>, new: Config) -> Result<()> {
        new.save()?;
        let model_changed = {
            let mut cfg = self.cfg.lock().unwrap();
            let changed = cfg.model != new.model;
            *cfg = new;
            changed
        };
        if model_changed {
            self.clone().load_model();
        }
        Ok(())
    }

    /// Hotkey down. `app` is the name of the app that has focus; its profile
    /// applies to this dictation.
    pub fn begin_recording(self: &Arc<Self>, app: &str) {
        self.start_recording(app, false);
    }

    /// Command hotkey down: records a spoken instruction for the selected text.
    pub fn begin_command(self: &Arc<Self>, app: &str) {
        self.start_recording(app, true);
    }

    fn start_recording(self: &Arc<Self>, app: &str, command: bool) {
        let mut rec = self.recording.lock().unwrap();
        if rec.is_some() {
            return;
        }
        let all = self.config();
        if all.profile_for(app).is_some_and(|p| p.block) {
            drop(rec);
            self.notice(format!("Dictation is off in {}.", app.trim()));
            return;
        }
        let cfg = all.for_app(app);
        if self.model.lock().unwrap().is_none() {
            drop(rec);
            let msg = if self.loading.load(Ordering::SeqCst) > 0 {
                "The speech model is still loading."
            } else {
                "No speech model yet. Choose or download one in Settings."
            };
            self.notice(msg);
            return;
        }
        let device = cfg.input_device.clone();
        let me = Arc::downgrade(self);
        let started = Instant::now();
        let capped = AtomicBool::new(false);
        match Recording::start(&device, move |level| {
            let Some(e) = me.upgrade() else { return };
            e.emit(Event::Level { level });
            // Runs on the mic thread, which `end_recording` would end up waiting
            // for, so hand the stop to another thread (once).
            if started.elapsed() >= MAX_RECORDING && !capped.swap(true, Ordering::SeqCst) {
                std::thread::spawn(move || {
                    e.notice(
                        "Reached the 10-minute recording limit; transcribing what was captured.",
                    );
                    e.end_recording_at(Some(started));
                });
            }
        }) {
            Ok(r) => {
                self.start_preview(&r);
                *rec = Some((r, started, app.to_string()));
                self.command_recording.store(command, Ordering::SeqCst);
                drop(rec);
                if command {
                    cleanup::prewarm_command(&cfg);
                } else {
                    cleanup::prewarm(&cfg);
                }
                self.emit(Event::State {
                    state: State::Recording,
                });
            }
            Err(e) => {
                drop(rec);
                self.notice(format!("Could not start the microphone: {e:#}"));
            }
        }
    }

    /// Starts the live preview for a recording that just started, if it is enabled.
    fn start_preview(self: &Arc<Self>, rec: &Recording) {
        let cfg = self.config();
        // Nothing would show it without the indicator.
        if !cfg.live_preview || !cfg.show_indicator {
            return;
        }
        let Some(transcriber) = self.model.lock().unwrap().as_ref().map(|(_, t)| t.clone()) else {
            return;
        };
        let me = Arc::downgrade(self);
        let preview = Preview::start(
            rec.tap(),
            transcriber,
            cfg.language,
            cfg.vocabulary,
            move |text| {
                if let Some(e) = me.upgrade() {
                    e.emit(Event::Partial { text: text.into() });
                }
            },
            // Counts and timings only: the preview text never goes to the log.
            |s| {
                log!(
                    "preview: {} passes (longest {:.2}s), {}stopped in {:.2}s",
                    s.passes,
                    s.busiest.as_secs_f32(),
                    if s.aborted { "aborted one, " } else { "" },
                    s.stop_latency.as_secs_f32()
                )
            },
        );
        *self.preview.lock().unwrap() = Some(preview);
    }

    /// Stops the live preview without waiting for it (a running pass is aborted) and
    /// clears the text. No preview text is emitted after this returns.
    fn stop_preview(&self) {
        if let Some(p) = self.preview.lock().unwrap().take() {
            p.stop();
            self.emit(Event::Partial {
                text: String::new(),
            });
        }
    }

    /// Hotkey up: transcribe, clean up and paste on the worker thread. Only stops
    /// the microphone here; the slow work happens off the caller's thread.
    pub fn end_recording(self: &Arc<Self>) {
        self.end_recording_at(None);
    }

    /// Ends the current recording; with `only`, only if it is the one started at that time.
    fn end_recording_at(self: &Arc<Self>, only: Option<Instant>) {
        let ((rec, started, app), command) = {
            let mut slot = self.recording.lock().unwrap();
            if only.is_some_and(|t| slot.as_ref().is_none_or(|(_, s, _)| *s != t)) {
                return;
            }
            let Some(taken) = slot.take() else { return };
            self.stop_preview();
            (taken, self.command_recording.swap(false, Ordering::SeqCst))
        };
        rec.stop();
        self.busy.fetch_add(1, Ordering::SeqCst);
        // Leave the Recording state now; the worker may still be on an earlier dictation.
        self.emit(Event::State {
            state: State::Transcribing,
        });
        let job = Job {
            rec,
            held: started.elapsed().as_secs_f32(),
            app,
            command,
        };
        if self.jobs.send(job).is_err() {
            self.busy.fetch_sub(1, Ordering::SeqCst);
            self.settle();
        }
    }

    /// Collects the samples of a stopped recording, skips taps and silence, and
    /// otherwise processes the dictation. Runs on the worker thread.
    fn run_job(&self, job: Job) {
        let samples = job.rec.finish();
        let secs = samples.len() as f32 / WHISPER_RATE as f32;
        if job.held < MIN_RECORDING_SECS || audio::rms(&samples) < SILENCE_RMS {
            log!("skipped a {secs:.1}s recording: too short or silent");
            // Its pre-started claude is not needed, unless a newer recording already
            // replaced it with its own.
            if self.recording.lock().unwrap().is_none() {
                if job.command {
                    cleanup::discard_command_warm();
                } else {
                    cleanup::discard_warm();
                }
            }
            return;
        }
        let result = if job.command {
            self.process_command(&samples, job.app)
        } else {
            self.process(&samples, job.app)
        };
        if let Err(e) = result {
            self.notice(format!("{e:#}"));
        }
    }

    /// Hotkey pressed again or Escape: drop the recording.
    pub fn cancel_recording(&self) {
        let command = {
            let mut slot = self.recording.lock().unwrap();
            if let Some((rec, _, _)) = slot.take() {
                self.stop_preview();
                // Dropping the handle also ends the mic thread; no need to wait for the samples.
                rec.stop();
            }
            self.command_recording.swap(false, Ordering::SeqCst)
        };
        if command {
            cleanup::discard_command_warm();
        } else {
            cleanup::discard_warm();
        }
        self.settle();
    }

    fn process(&self, samples: &[f32], app: String) -> Result<()> {
        // Owned here so every early return kills it.
        let warm = cleanup::take_warm();
        let cfg = self.config().for_app(&app);
        let transcriber = self
            .model
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, t)| t.clone())
            .ok_or_else(|| anyhow!("the speech model was unloaded"))?;
        let started = Instant::now();
        self.emit_progress(State::Transcribing);
        let raw = transcriber.transcribe(samples, &cfg.language, &cfg.vocabulary)?;
        let audio_secs = samples.len() as f32 / WHISPER_RATE as f32;
        log!(
            "whisper: {audio_secs:.1}s of audio in {:.2}s",
            started.elapsed().as_secs_f32()
        );
        if raw.is_empty() {
            log!("nothing recognised");
            return Ok(());
        }

        // Rules go first so Claude sees the right spellings, and again afterwards in
        // case it rephrased. `raw` stays what whisper heard, for the history.
        let prepared = replace::apply_before_cleanup(&cfg.replacements, &raw).into_owned();
        let (text, cleaned) = if cleanup::wanted(&prepared, &cfg) {
            self.emit_progress(State::Cleaning);
            let t = Instant::now();
            match cleanup::clean(&prepared, &cfg, warm) {
                Ok(c) => {
                    log!("claude: {:.2}s", t.elapsed().as_secs_f32());
                    (c, true)
                }
                Err(e) => {
                    log!("cleanup skipped: {e:#}");
                    (tidy::without_claude(&cfg, &raw, &prepared), false)
                }
            }
        } else {
            (tidy::without_claude(&cfg, &raw, &prepared), false)
        };
        let text = replace::apply(&cfg.replacements, &text).into_owned();

        // A failed paste must not lose the dictation: keep it on the clipboard and
        // still record it in the history.
        let pasted = if cfg.auto_paste {
            match paste::paste(&text, cfg.restore_clipboard) {
                Ok(()) => true,
                Err(e) => {
                    if let Err(e) = paste::copy(&text) {
                        log!("copy failed: {e:#}");
                    }
                    self.notice(format!("Could not paste, copied instead: {e:#}"));
                    false
                }
            }
        } else {
            paste::copy(&text)?;
            false
        };

        let entry = Entry {
            id: now_ms(),
            app,
            raw,
            text,
            cleaned,
            pasted,
            audio_secs,
            processing_secs: started.elapsed().as_secs_f32(),
            command: false,
        };
        if let Err(e) = self
            .history
            .lock()
            .unwrap()
            .add(entry.clone(), cfg.history_limit)
        {
            log!("could not save history: {e:#}");
        }
        self.emit(Event::Dictation { entry });
        Ok(())
    }

    /// A voice command: copies the selection, transcribes the instruction, asks
    /// Claude and pastes the answer over the selection (or at the cursor when
    /// nothing was selected). If anything fails before the paste, the target app is
    /// left as it was; the spoken instruction itself is never pasted.
    fn process_command(&self, samples: &[f32], app: String) -> Result<()> {
        // Owned here so every early return kills it.
        let warm = cleanup::take_command_warm();
        let cfg = self.config();
        let transcriber = self
            .model
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, t)| t.clone())
            .ok_or_else(|| anyhow!("the speech model was unloaded"))?;
        let started = Instant::now();

        // Copy now, right after the keys came up: the shortcut's modifiers are
        // released, and the user has not yet moved on to another selection.
        let selection = match paste::copy_selection().context("Could not read the selection")? {
            Selection::Text(t) if t.trim().is_empty() => None,
            Selection::Text(t) => Some(t),
            Selection::Nothing => None,
            Selection::NotText => {
                return Err(anyhow!(
                    "The selection isn't text, so the command can't use it. Nothing was changed."
                ));
            }
        };
        if let Some(sel) = &selection {
            cleanup::check_selection(sel)?;
        }

        self.emit_progress(State::Transcribing);
        let raw = transcriber.transcribe(samples, &cfg.language, &cfg.vocabulary)?;
        let audio_secs = samples.len() as f32 / WHISPER_RATE as f32;
        if raw.is_empty() {
            self.notice("Didn't catch a command. Nothing was changed.");
            return Ok(());
        }
        // Rules fix names in the instruction; the result is Claude's text and is
        // left alone (a snippet trigger in it would be a surprise).
        let instruction = replace::apply(&cfg.replacements, &raw);

        self.emit_progress(State::Thinking);
        let t = Instant::now();
        let text = cleanup::apply_command(&instruction, selection.as_deref(), &cfg, warm)
            .map_err(|e| anyhow!("The command failed, nothing was changed: {e:#}"))?;
        log!(
            "command: claude {:.2}s, selection {} chars",
            t.elapsed().as_secs_f32(),
            selection.as_ref().map_or(0, |s| s.chars().count())
        );

        let pasted = if cfg.auto_paste {
            match paste::paste(&text, cfg.restore_clipboard) {
                Ok(()) => true,
                Err(e) => {
                    if let Err(e) = paste::copy(&text) {
                        log!("copy failed: {e:#}");
                    }
                    self.notice(format!("Could not paste, copied instead: {e:#}"));
                    false
                }
            }
        } else {
            paste::copy(&text)?;
            false
        };

        let entry = Entry {
            id: now_ms(),
            app,
            raw,
            text,
            cleaned: true,
            pasted,
            audio_secs,
            processing_secs: started.elapsed().as_secs_f32(),
            command: true,
        };
        if let Err(e) = self
            .history
            .lock()
            .unwrap()
            .add(entry.clone(), cfg.history_limit)
        {
            log!("could not save history: {e:#}");
        }
        self.emit(Event::Dictation { entry });
        Ok(())
    }

    pub fn history(&self, limit: usize) -> Vec<Entry> {
        self.history.lock().unwrap().recent(limit)
    }

    /// Runs Claude cleanup again on an entry's raw transcript with the current
    /// settings and the profile for its app, on its own thread. Copies the result
    /// to the clipboard (no paste), updates the entry and reports through
    /// `Recleaned`. Leaves `State` alone.
    pub fn reclean(self: &Arc<Self>, id: u64) {
        let Some(entry) = self.history.lock().unwrap().get(id) else {
            self.notice("That dictation no longer exists.");
            self.emit(Event::Recleaned { id, entry: None });
            return;
        };
        if entry.command {
            self.notice("Clean Up Again is not available for voice commands.");
            self.emit(Event::Recleaned { id, entry: None });
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let cfg = me.config().for_app(&entry.app);
            let t = Instant::now();
            // Same replacement passes as a live dictation.
            let prepared = replace::apply_before_cleanup(&cfg.replacements, &entry.raw);
            let updated = match cleanup::clean(&prepared, &cfg, None) {
                Ok(text) => {
                    let text = replace::apply(&cfg.replacements, &text).into_owned();
                    log!("re-clean: claude {:.2}s", t.elapsed().as_secs_f32());
                    me.store_recleaned(id, text)
                }
                Err(e) => {
                    me.notice(format!("Clean up again failed: {e:#}"));
                    None
                }
            };
            me.emit(Event::Recleaned { id, entry: updated });
        });
    }

    /// Writes new text into the entry as it is now (a dictation may have touched
    /// the history meanwhile) and copies it. None if the entry is gone or unsaved.
    fn store_recleaned(&self, id: u64, text: String) -> Option<Entry> {
        let mut history = self.history.lock().unwrap();
        let Some(mut entry) = history.get(id) else {
            drop(history);
            self.notice("That dictation was deleted before cleanup finished.");
            return None;
        };
        entry.text = text;
        entry.cleaned = true;
        match history.update(entry.clone()) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                drop(history);
                self.notice(format!("Could not save the cleaned text: {e:#}"));
                return None;
            }
        }
        drop(history);
        if let Err(e) = paste::copy(&entry.text) {
            self.notice(format!("Cleaned up, but could not copy it: {e:#}"));
        }
        Some(entry)
    }

    pub fn delete_history(&self, id: u64) -> Result<()> {
        self.history.lock().unwrap().delete(id)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.history.lock().unwrap().clear()
    }

    /// Downloads a model on a background thread, reporting progress as events.
    /// Selects it when done if no model is loaded yet.
    pub fn download_model(self: &Arc<Self>, name: &str) {
        let me = self.clone();
        let name = name.to_string();
        std::thread::spawn(move || {
            let result = models::download(&name, |received, total| {
                me.emit(Event::Download {
                    name: name.clone(),
                    received,
                    total,
                    done: false,
                    error: None,
                })
            });
            let error = result.as_ref().err().map(|e| format!("{e:#}"));
            me.emit(Event::Download {
                name: name.clone(),
                received: 0,
                total: 0,
                done: true,
                error: error.clone(),
            });
            match result {
                Ok(path) => {
                    log!("downloaded {}", path.display());
                    if me.model.lock().unwrap().is_none() {
                        let mut cfg = me.config();
                        cfg.model = path;
                        if let Err(e) = me.set_config(cfg) {
                            me.notice(format!("Could not save settings: {e:#}"));
                        }
                    }
                }
                Err(_) => me.notice(format!(
                    "Downloading {name} failed: {}",
                    error.unwrap_or_default()
                )),
            }
        });
    }
}
