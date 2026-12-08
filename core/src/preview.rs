//! Live preview: while a recording runs, a background thread transcribes the last
//! few seconds now and then so the app can show the words recognised so far.
//!
//! The preview is display-only. Its text is never logged, stored, cleaned up or
//! pasted; the dictation itself is still transcribed from the full audio after the
//! key is released, and stopping the preview aborts a pass that is still running.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::audio::{self, Tap};
use crate::stt::Transcriber;

/// Only the tail is transcribed, so each pass costs about the same however long the
/// recording gets. The pill shows one line (~10 words, ~4 s of speech); the rest is
/// context that makes those words come out right.
pub const WINDOW_SECS: f32 = 8.0;
/// No pass before there is this much audio.
const MIN_AUDIO_SECS: f32 = 1.0;
/// Or until this much new audio has arrived since the last pass.
const MIN_GROWTH_SECS: f32 = 0.5;
/// Below this RMS level, new audio is silence and would not change the text.
const SILENCE_RMS: f32 = 0.002;
/// The shortest wait between passes.
const MIN_INTERVAL: Duration = Duration::from_millis(600);
/// Wait at least this many times as long as the last pass took, so the preview
/// keeps the GPU busy at most about half the time and the final pass usually
/// starts on an idle GPU.
const IDLE_FACTOR: u32 = 1;

/// What the preview did, for the log and `murmur-cli simulate`.
#[derive(Debug, Default, Clone)]
pub struct Stats {
    /// Passes that finished.
    pub passes: u32,
    /// Times the thread woke and found nothing worth transcribing.
    pub skipped: u32,
    /// Whether a pass was running when the preview was stopped.
    pub aborted: bool,
    pub busiest: Duration,
    pub total: Duration,
    /// From `stop` until the thread was done (a running pass included).
    pub stop_latency: Duration,
}

/// When to run the next pass. Pure, so the decisions can be tested.
#[derive(Debug, Default, Clone, Copy)]
struct Schedule {
    /// Seconds captured when the last pass ran.
    last_total: f32,
    last_took: Duration,
}

impl Schedule {
    fn delay(&self) -> Duration {
        MIN_INTERVAL.max(self.last_took * IDLE_FACTOR)
    }

    /// Whether audio of `total` seconds is worth a pass; `new_rms` is the level of
    /// what arrived since the last one.
    fn should_run(&self, total: f32, new_rms: f32) -> bool {
        total >= MIN_AUDIO_SECS
            && total - self.last_total >= MIN_GROWTH_SECS
            && new_rms >= SILENCE_RMS
    }
}

struct Shared {
    /// Set by `stop`; holds the time it was stopped. Emitting holds this lock, so no
    /// text is reported after `stop` returns.
    stopped: Mutex<Option<Instant>>,
    wake: Condvar,
    /// The same signal, readable from whisper's abort callback without locking.
    abort: AtomicBool,
}

/// A running preview. Dropping it stops it without waiting.
pub struct Preview {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<Stats>>,
}

impl Preview {
    /// Starts previewing `tap`. `on_text` gets each new preview text (on the preview
    /// thread); `on_exit` gets the stats when the thread ends.
    pub fn start(
        tap: Tap,
        transcriber: Arc<Transcriber>,
        language: String,
        vocabulary: String,
        on_text: impl Fn(&str) + Send + 'static,
        on_exit: impl FnOnce(&Stats) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            stopped: Mutex::new(None),
            wake: Condvar::new(),
            abort: AtomicBool::new(false),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("murmur-preview".into())
            .spawn(move || {
                let stats = run(&s, &tap, &transcriber, &language, &vocabulary, &on_text);
                on_exit(&stats);
                stats
            })
            .ok();
        Self { shared, thread }
    }

    /// Stops the preview and aborts a running pass. Returns at once.
    pub fn stop(&self) {
        let mut stopped = self.shared.stopped.lock().unwrap();
        stopped.get_or_insert_with(Instant::now);
        self.shared.abort.store(true, Ordering::Relaxed);
        self.shared.wake.notify_all();
    }

    /// Stops the preview and waits for its thread.
    pub fn finish(mut self) -> Stats {
        self.stop();
        self.thread
            .take()
            .and_then(|t| t.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    shared: &Shared,
    tap: &Tap,
    transcriber: &Transcriber,
    language: &str,
    vocabulary: &str,
    on_text: &dyn Fn(&str),
) -> Stats {
    let mut stats = Stats::default();
    let mut schedule = Schedule::default();
    let mut shown = String::new();
    // Created lazily (it allocates GPU buffers) and reused for every pass.
    let mut state = None;
    loop {
        {
            let stopped = shared.stopped.lock().unwrap();
            let (stopped, _) = shared
                .wake
                .wait_timeout_while(stopped, schedule.delay(), |s| s.is_none())
                .unwrap();
            if let Some(at) = *stopped {
                stats.stop_latency = at.elapsed();
                return stats;
            }
        }
        let (samples, total) = tap.snapshot(WINDOW_SECS);
        let new =
            ((total - schedule.last_total).min(WINDOW_SECS) * audio::WHISPER_RATE as f32) as usize;
        let new_rms = audio::rms(&samples[samples.len().saturating_sub(new)..]);
        if !schedule.should_run(total, new_rms) {
            stats.skipped += 1;
            continue;
        }
        if state.is_none() {
            match transcriber.new_state() {
                Ok(s) => state = Some(s),
                Err(_) => return stats,
            }
        }
        let Some(st) = state.as_mut() else {
            return stats;
        };
        // Creating the state takes a moment; don't start a pass if stopped meanwhile.
        if shared.abort.load(Ordering::Relaxed) {
            continue;
        }
        let t = Instant::now();
        let result =
            transcriber.transcribe_preview(st, &samples, language, vocabulary, &shared.abort);
        let took = t.elapsed();
        schedule = Schedule {
            last_total: total,
            last_took: took,
        };
        match result {
            Ok(Some(text)) => {
                stats.passes += 1;
                stats.total += took;
                stats.busiest = stats.busiest.max(took);
                // An empty result (a pause filling the window) would blank the
                // pill; keep showing the last words instead.
                let stopped = shared.stopped.lock().unwrap();
                if stopped.is_none() && !text.is_empty() && text != shown {
                    on_text(&text);
                    shown = text;
                }
            }
            Ok(None) => {
                stats.aborted = true;
                // The loop sees the stop and records the latency.
            }
            // A failed pass only costs the preview; try again next time.
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_enough_audio() {
        let s = Schedule::default();
        assert!(!s.should_run(0.5, 0.1));
        assert!(s.should_run(1.2, 0.1));
    }

    #[test]
    fn skips_when_the_buffer_has_not_grown_enough() {
        let s = Schedule {
            last_total: 4.0,
            last_took: Duration::ZERO,
        };
        assert!(!s.should_run(4.2, 0.1));
        assert!(s.should_run(4.6, 0.1));
    }

    #[test]
    fn skips_when_the_new_audio_is_silent() {
        let s = Schedule {
            last_total: 4.0,
            last_took: Duration::ZERO,
        };
        assert!(!s.should_run(6.0, 0.0005));
    }

    #[test]
    fn interval_follows_the_last_pass() {
        let quick = Schedule {
            last_total: 0.0,
            last_took: Duration::from_millis(100),
        };
        assert_eq!(quick.delay(), MIN_INTERVAL);
        let slow = Schedule {
            last_total: 0.0,
            last_took: Duration::from_millis(900),
        };
        assert_eq!(slow.delay(), Duration::from_millis(900));
    }
}
