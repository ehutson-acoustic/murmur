use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MODEL_FILE: &str = "ggml-large-v3-turbo-q5_0.bin";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Path to a whisper.cpp ggml model file.
    pub model: PathBuf,
    /// Hold-to-talk shortcut, e.g. "Alt+Space" or "Control+Shift+KeyD".
    pub hotkey: String,
    /// Spoken language code ("en", "de", ...) or "auto".
    pub language: String,
    /// Words whisper should expect (names, jargon). Passed as its initial prompt.
    pub vocabulary: String,
    /// Tidy the transcript with Claude (through the `claude` CLI) before pasting.
    pub cleanup: bool,
    /// Model alias or id given to `claude --model`.
    pub claude_model: String,
    /// Give up on cleanup after this long and paste the raw transcript.
    pub claude_timeout_secs: u64,
    /// Extra instructions appended to the cleanup prompt (style, formatting).
    pub cleanup_instructions: String,
    /// Put the previous clipboard contents back after pasting.
    pub restore_clipboard: bool,
    /// Play a sound when recording starts and stops (macOS).
    pub sounds: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: data_dir().join("models").join(DEFAULT_MODEL_FILE),
            hotkey: "Alt+Space".into(),
            language: "en".into(),
            vocabulary: String::new(),
            cleanup: true,
            claude_model: "haiku".into(),
            claude_timeout_secs: 15,
            cleanup_instructions: String::new(),
            restore_clipboard: true,
            sounds: true,
        }
    }
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("murmur")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

impl Config {
    /// Loads the config file, writing one with the defaults on first run.
    pub fn load() -> Result<Self> {
        let path = config_path();
        if !path.exists() {
            let cfg = Config::default();
            std::fs::create_dir_all(data_dir())?;
            std::fs::write(&path, toml::to_string_pretty(&cfg)?)?;
            return Ok(cfg);
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}
