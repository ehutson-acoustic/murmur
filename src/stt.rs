//! Speech to text with whisper.cpp.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::audio::WHISPER_RATE;

pub struct Transcriber {
    ctx: WhisperContext,
    language: String,
    vocabulary: String,
}

impl Transcriber {
    pub fn load(model: &Path, language: &str, vocabulary: &str) -> Result<Self> {
        if !model.exists() {
            return Err(anyhow!(
                "whisper model not found at {}. Run scripts/download-model.sh first.",
                model.display()
            ));
        }
        // Route whisper.cpp's own logging away from stderr.
        whisper_rs::install_logging_hooks();
        let path = model.to_str().context("model path is not UTF-8")?;
        let ctx = WhisperContext::new_with_params(path, WhisperContextParameters::default())
            .map_err(|e| anyhow!("loading {}: {e}", model.display()))?;
        Ok(Self {
            ctx,
            language: language.to_string(),
            vocabulary: vocabulary.to_string(),
        })
    }

    pub fn transcribe(&self, samples: &[f32]) -> Result<String> {
        // whisper.cpp wants at least one second of audio.
        let mut audio = samples.to_vec();
        let min = WHISPER_RATE as usize + WHISPER_RATE as usize / 10;
        if audio.len() < min {
            audio.resize(min, 0.0);
        }

        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| anyhow!("creating whisper state: {e}"))?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let lang = if self.language == "auto" {
            None
        } else {
            Some(self.language.as_str())
        };
        params.set_language(lang);
        if !self.vocabulary.is_empty() {
            params.set_initial_prompt(&self.vocabulary);
        }
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        state
            .full(params, &audio)
            .map_err(|e| anyhow!("running whisper: {e}"))?;

        let mut text = String::new();
        for segment in state.as_iter() {
            let s = segment
                .to_str_lossy()
                .map_err(|e| anyhow!("reading a segment: {e}"))?;
            text.push_str(&s);
        }
        Ok(strip_annotations(text.trim()))
    }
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
    use super::strip_annotations;

    #[test]
    fn strips_markers() {
        assert_eq!(strip_annotations("[BLANK_AUDIO]"), "");
        assert_eq!(strip_annotations("Hello (music) there"), "Hello there");
        assert_eq!(strip_annotations("Plain text."), "Plain text.");
    }
}
