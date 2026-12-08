use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MODEL_FILE: &str = "ggml-large-v3-turbo-q5_0.bin";

/// Settings, stored as TOML in the data folder. The app edits them through
/// `murmur_get_config` / `murmur_set_config` as JSON with the same field names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Path to a whisper.cpp ggml model file.
    pub model: PathBuf,
    /// Hold-to-talk shortcut: macOS virtual key code (49 = Space).
    pub hotkey_key_code: u32,
    /// Carbon modifier mask: cmd 256, shift 512, option 2048, control 4096.
    pub hotkey_modifiers: u32,
    /// Microphone name; empty for the system default.
    pub input_device: String,
    /// Spoken language code ("en", "de", ...) or "auto".
    pub language: String,
    /// Words whisper should expect (names, jargon). Passed as its initial prompt.
    pub vocabulary: String,
    /// Tidy the transcript with Claude (through the `claude` CLI) before pasting.
    pub cleanup: bool,
    /// Model alias or id given to `claude --model`.
    pub claude_model: String,
    /// Give up on cleanup after this long and use the raw transcript.
    pub claude_timeout_secs: u64,
    /// Replaces the built-in cleanup system prompt; empty uses the built-in one.
    pub cleanup_prompt: String,
    /// Extra instructions appended to the cleanup prompt (style, formatting).
    pub cleanup_instructions: String,
    /// Paste into the focused app; when off, the text is only copied.
    pub auto_paste: bool,
    /// Put the previous clipboard contents back after pasting.
    pub restore_clipboard: bool,
    /// Play a sound when recording starts and stops.
    pub sounds: bool,
    /// Show the floating "listening" indicator while recording.
    pub show_indicator: bool,
    /// Number of dictations kept in the history (0 = keep none).
    pub history_limit: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: models_dir().join(DEFAULT_MODEL_FILE),
            hotkey_key_code: 49,
            hotkey_modifiers: 2048,
            input_device: String::new(),
            language: "en".into(),
            vocabulary: String::new(),
            cleanup: true,
            claude_model: "haiku".into(),
            claude_timeout_secs: 15,
            cleanup_prompt: String::new(),
            cleanup_instructions: String::new(),
            auto_paste: true,
            restore_clipboard: true,
            sounds: true,
            show_indicator: true,
            history_limit: 500,
        }
    }
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("murmur")
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

impl Config {
    /// Loads the config file, writing one with the defaults on first run.
    /// Unknown keys (from older versions) are ignored; missing ones get defaults.
    pub fn load() -> Result<Self> {
        let path = config_path();
        if !path.exists() {
            let cfg = Config::default();
            cfg.save()?;
            return Ok(cfg);
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        std::fs::create_dir_all(data_dir())?;
        let tmp = config_path().with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, config_path())?;
        Ok(())
    }
}
