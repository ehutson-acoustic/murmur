use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::replace::Replacement;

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
    /// Exact corrections and snippets applied before and after cleanup.
    pub replacements: Vec<Replacement>,
    /// Paste transcripts with fewer words than this as they are (0 = always clean up).
    pub cleanup_min_words: usize,
    /// When Claude is not used (off, skipped, failed), still remove filler words
    /// locally (see `tidy`) instead of pasting the raw transcript.
    pub local_tidy: bool,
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
    /// Tap the shortcut to start and tap again to stop, instead of holding it.
    /// Holding still works as hold-to-talk.
    pub hands_free: bool,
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
            replacements: Vec::new(),
            cleanup_min_words: 0,
            local_tidy: true,
            auto_paste: true,
            restore_clipboard: true,
            sounds: true,
            show_indicator: true,
            history_limit: 500,
            hands_free: false,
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
        Self::load_from(&config_path())
    }

    fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            let cfg = Config::default();
            cfg.save_to(path)?;
            return Ok(cfg);
        }
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&config_path())
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("config.toml")
    }

    fn custom() -> Config {
        Config {
            model: PathBuf::from("/tmp/model.bin"),
            hotkey_key_code: 40,
            hotkey_modifiers: 256,
            input_device: "USB Mic".into(),
            language: "de".into(),
            vocabulary: "Murmur, whisper".into(),
            cleanup: false,
            claude_model: "sonnet".into(),
            claude_timeout_secs: 30,
            cleanup_prompt: "Be brief.".into(),
            cleanup_instructions: "No emoji.".into(),
            cleanup_min_words: 4,
            local_tidy: false,
            replacements: vec![
                Replacement {
                    from: "jira".into(),
                    to: "Jira".into(),
                },
                Replacement {
                    from: "insert signature".into(),
                    to: "Best,\nEric \"E\" H\\".into(),
                },
            ],
            auto_paste: false,
            restore_clipboard: false,
            sounds: false,
            show_indicator: false,
            history_limit: 7,
            hands_free: true,
        }
    }

    #[test]
    fn toml_save_and_load_round_trip() {
        let path = temp_path("toml");
        let cfg = custom();
        cfg.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).unwrap(), cfg);
    }

    #[test]
    fn first_load_writes_defaults() {
        let path = temp_path("first");
        assert_eq!(Config::load_from(&path).unwrap(), Config::default());
        assert!(path.exists());
    }

    #[test]
    fn json_round_trip() {
        let cfg = custom();
        let json = serde_json::to_string(&cfg).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), cfg);
    }

    #[test]
    fn missing_keys_take_defaults() {
        let cfg: Config = toml::from_str("language = \"fr\"").unwrap();
        assert_eq!(
            cfg,
            Config {
                language: "fr".into(),
                ..Config::default()
            }
        );
        let cfg: Config = serde_json::from_str("{\"history_limit\": 3}").unwrap();
        assert_eq!(cfg.history_limit, 3);
        assert_eq!(cfg.language, "en");
    }

    #[test]
    fn replacements_round_trip_as_toml_array_of_tables() {
        let path = temp_path("replacements");
        let cfg = custom();
        cfg.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[replacements]]"), "{text}");
        assert_eq!(
            Config::load_from(&path).unwrap().replacements,
            cfg.replacements
        );
    }

    #[test]
    fn older_config_without_replacements_loads() {
        let path = temp_path("older");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "language = \"fr\"\nsounds = false\n").unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert!(cfg.replacements.is_empty());
        assert_eq!(cfg.language, "fr");
    }

    #[test]
    fn replacement_with_missing_field_takes_default() {
        let cfg: Config =
            toml::from_str("[[replacements]]\nfrom = \"a\"\n[[replacements]]\nto = \"b\"").unwrap();
        assert_eq!(cfg.replacements.len(), 2);
        assert_eq!(cfg.replacements[0].to, "");
        let cfg: Config =
            serde_json::from_str("{\"replacements\": [{\"from\": \"x\", \"to\": \"y\"}]}").unwrap();
        assert_eq!(cfg.replacements[0].to, "y");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let cfg: Config = toml::from_str("old_setting = true\nsounds = false").unwrap();
        assert!(!cfg.sounds);
        let cfg: Config = serde_json::from_str("{\"future\": [1, 2], \"cleanup\": false}").unwrap();
        assert!(!cfg.cleanup);
    }
}
