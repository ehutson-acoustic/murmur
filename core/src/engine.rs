//! The engine behind the app: one per process. It owns the config, the loaded
//! whisper model, the recording in progress and the history, and reports what
//! happens through one event callback.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::audio::{self, Recording, WHISPER_RATE};
use crate::config::Config;
use crate::history::{Entry, History};
use crate::stt::Transcriber;
use crate::{cleanup, log, models, paste};

/// Recordings shorter than this are treated as an accidental tap.
const MIN_RECORDING_SECS: f32 = 0.3;
/// Below this RMS level the recording is treated as silence.
const SILENCE_RMS: f32 = 0.002;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Loading,
    Idle,
    Recording,
    Transcribing,
    Cleaning,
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
    Dictation {
        entry: Entry,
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

pub struct Engine {
    cfg: Mutex<Config>,
    model: Mutex<Option<(PathBuf, Arc<Transcriber>)>>,
    recording: Mutex<Option<(Recording, Instant, String)>>,
    history: Mutex<History>,
    busy: AtomicUsize,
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
    let engine = Arc::new(Engine {
        cfg: Mutex::new(cfg),
        model: Mutex::new(None),
        recording: Mutex::new(None),
        history: Mutex::new(History::load()),
        busy: AtomicUsize::new(0),
        loading: AtomicUsize::new(0),
        sink,
    });
    let engine = ENGINE.get_or_init(|| engine);
    log!("murmur-core {} started", env!("CARGO_PKG_VERSION"));
    engine.clone().load_model();
    Ok(engine)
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

    /// Hotkey down. `app` is the name of the app that has focus.
    pub fn begin_recording(self: &Arc<Self>, app: &str) {
        let mut rec = self.recording.lock().unwrap();
        if rec.is_some() {
            return;
        }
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
        let device = self.cfg.lock().unwrap().input_device.clone();
        let me = Arc::downgrade(self);
        match Recording::start(&device, move |level| {
            if let Some(e) = me.upgrade() {
                e.emit(Event::Level { level });
            }
        }) {
            Ok(r) => {
                *rec = Some((r, Instant::now(), app.to_string()));
                drop(rec);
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

    /// Hotkey up: transcribe, clean up and paste on a worker thread.
    pub fn end_recording(self: &Arc<Self>) {
        let Some((rec, started, app)) = self.recording.lock().unwrap().take() else {
            return;
        };
        let held = started.elapsed().as_secs_f32();
        let samples = rec.finish();
        let secs = samples.len() as f32 / WHISPER_RATE as f32;
        if held < MIN_RECORDING_SECS || audio::rms(&samples) < SILENCE_RMS {
            log!("skipped a {secs:.1}s recording: too short or silent");
            self.settle();
            return;
        }
        self.busy.fetch_add(1, Ordering::SeqCst);
        let me = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = me.process(&samples, app) {
                me.notice(format!("{e:#}"));
            }
            me.busy.fetch_sub(1, Ordering::SeqCst);
            me.settle();
        });
    }

    /// Hotkey pressed again or Escape: drop the recording.
    pub fn cancel_recording(&self) {
        if let Some((rec, _, _)) = self.recording.lock().unwrap().take() {
            drop(rec.finish());
        }
        self.settle();
    }

    fn process(&self, samples: &[f32], app: String) -> Result<()> {
        let cfg = self.config();
        let transcriber = self
            .model
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, t)| t.clone())
            .ok_or_else(|| anyhow!("the speech model was unloaded"))?;
        let started = Instant::now();
        self.emit(Event::State {
            state: State::Transcribing,
        });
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

        let (text, cleaned) = if cfg.cleanup {
            self.emit(Event::State {
                state: State::Cleaning,
            });
            let t = Instant::now();
            match cleanup::clean(&raw, &cfg) {
                Ok(c) => {
                    log!("claude: {:.2}s", t.elapsed().as_secs_f32());
                    (c, true)
                }
                Err(e) => {
                    log!("cleanup skipped: {e:#}");
                    (raw.clone(), false)
                }
            }
        } else {
            (raw.clone(), false)
        };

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
