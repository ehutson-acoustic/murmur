//! Speech to text with whisper.cpp.

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, anyhow};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::audio::WHISPER_RATE;

pub struct Transcriber {
    ctx: WhisperContext,
}

impl Transcriber {
    pub fn load(model: &Path) -> Result<Self> {
        if !model.exists() {
            return Err(anyhow!(
                "whisper model not found at {}. Choose or download a model in Settings.",
                model.display()
            ));
        }
        // Route whisper.cpp's own logging away from stderr.
        whisper_rs::install_logging_hooks();
        let path = model.to_str().context("model path is not UTF-8")?;
        let ctx = WhisperContext::new_with_params(path, WhisperContextParameters::default())
            .map_err(|e| anyhow!("loading {}: {e}", model.display()))?;
        Ok(Self { ctx })
    }

    /// `language` is a code such as "en", or "auto"; `vocabulary` primes whisper with
    /// names and jargon it should expect.
    pub fn transcribe(&self, samples: &[f32], language: &str, vocabulary: &str) -> Result<String> {
        let audio = pad(samples);
        let mut state = self.new_state()?;
        state
            .full(params(language, vocabulary), &audio)
            .map_err(|e| anyhow!("running whisper: {e}"))?;
        collect(&state)
    }

    /// A whisper state to reuse across `transcribe_preview` calls.
    pub fn new_state(&self) -> Result<WhisperState> {
        self.ctx
            .create_state()
            .map_err(|e| anyhow!("creating whisper state: {e}"))
    }

    /// A quick, rough pass for the live preview: the encoder only looks at as much
    /// audio as there is (instead of a full 30 s window), and setting `abort` stops it
    /// after the current encoder or decoder step. Returns None if it was aborted.
    pub fn transcribe_preview(
        &self,
        state: &mut WhisperState,
        samples: &[f32],
        language: &str,
        vocabulary: &str,
        abort: &AtomicBool,
    ) -> Result<Option<String>> {
        let audio = pad(samples);
        let mut params = params(language, vocabulary);
        params.set_audio_ctx(preview_audio_ctx(audio.len()));
        params.set_no_timestamps(true);
        unsafe extern "C" fn aborted(flag: *mut c_void) -> bool {
            // SAFETY: `flag` is the `abort` reference below, alive for the whole `full` call.
            unsafe { (*(flag as *const AtomicBool)).load(Ordering::Relaxed) }
        }
        // whisper-rs's `set_abort_callback_safe` casts its boxed closure to the wrong
        // type, so pass a plain function and the flag's address instead.
        // SAFETY: `aborted` only reads the AtomicBool, which outlives `state.full`.
        unsafe {
            params.set_abort_callback(Some(aborted));
            params.set_abort_callback_user_data(abort as *const AtomicBool as *mut c_void);
        }
        let result = state.full(params, &audio);
        if abort.load(Ordering::Relaxed) {
            return Ok(None);
        }
        result.map_err(|e| anyhow!("running whisper: {e}"))?;
        collect(state).map(Some)
    }
}

/// whisper.cpp wants at least one second of audio.
fn pad(samples: &[f32]) -> Vec<f32> {
    let mut audio = samples.to_vec();
    let min = WHISPER_RATE as usize + WHISPER_RATE as usize / 10;
    if audio.len() < min {
        audio.resize(min, 0.0);
    }
    audio
}

/// Encoder frames covering `samples` at 16 kHz (whisper uses 50 per second, 1500 for
/// its full 30 s window), plus headroom. With large-v3-turbo, 64 or 200 frames of
/// headroom made whisper loop ("So here So here ...") and such passes took seconds;
/// 300 was clean and an 8 s window took ~0.55 s instead of ~1.3 s at the full 1500.
fn preview_audio_ctx(samples: usize) -> i32 {
    let frames = samples.div_ceil(WHISPER_RATE as usize / 50) + 300;
    frames.min(1500) as i32
}

fn params<'a>(language: &'a str, vocabulary: &str) -> FullParams<'a, 'a> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    let lang = if language == "auto" {
        None
    } else {
        Some(language)
    };
    params.set_language(lang);
    if !vocabulary.is_empty() {
        params.set_initial_prompt(vocabulary);
    }
    params.set_no_context(true);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params
}

fn collect(state: &WhisperState) -> Result<String> {
    let mut text = String::new();
    for segment in state.as_iter() {
        let s = segment
            .to_str_lossy()
            .map_err(|e| anyhow!("reading a segment: {e}"))?;
        text.push_str(&s);
    }
    Ok(strip_annotations(text.trim()))
}

/// Drops whisper's non-speech markers such as "[BLANK_AUDIO]" or "(music)".
fn strip_annotations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut closer = ' ';
    for c in text.chars() {
        match c {
            '[' | '(' if depth == 0 => {
                depth = 1;
                closer = if c == '[' { ']' } else { ')' };
            }
            c if depth > 0 && c == closer => depth = 0,
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{preview_audio_ctx, strip_annotations};

    #[test]
    fn preview_audio_ctx_covers_the_audio() {
        // 1.1 s minimum: 55 frames + headroom.
        assert_eq!(preview_audio_ctx(17_600), 55 + 300);
        assert_eq!(preview_audio_ctx(16_000 * 8), 400 + 300);
        // Never more than whisper's full window.
        assert_eq!(preview_audio_ctx(16_000 * 40), 1500);
    }

    #[test]
    fn strips_markers() {
        assert_eq!(strip_annotations("[BLANK_AUDIO]"), "");
        assert_eq!(strip_annotations("Hello (music) there"), "Hello there");
        assert_eq!(strip_annotations("Plain text."), "Plain text.");
    }
}
