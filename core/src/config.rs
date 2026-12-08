use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::replace::Replacement;

pub const DEFAULT_MODEL_FILE: &str = "ggml-large-v3-turbo-q5_0.bin";

/// `command_hotkey_key_code` when no command shortcut is set. Key code 0 is a real
/// key (A), so "not set" needs a value no keyboard produces.
pub const NO_HOTKEY: u32 = u32::MAX;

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
    /// Per-app overrides, chosen by the app that has focus when recording starts.
    pub profiles: Vec<AppProfile>,
    /// Hold-to-talk shortcut for voice commands on the selected text, or
    /// [`NO_HOTKEY`] for none. Same encoding as `hotkey_key_code`.
    pub command_hotkey_key_code: u32,
    pub command_hotkey_modifiers: u32,
    /// Model for voice commands. Separate from `claude_model` because rewriting,
    /// translating and writing need a stronger model than tidying a transcript.
    pub command_model: String,
    /// Optional: send cleanup and commands straight to the Anthropic API instead of
    /// the Claude Code CLI, when an API key is stored in the Keychain (see `api`).
    /// Any failure falls back to the CLI. The key itself is never in this file.
    pub use_api_key: bool,
    /// Show the words recognised so far in the indicator while recording. Display
    /// only; the dictation is still transcribed in full after the key is released.
    pub live_preview: bool,
}

/// Overrides for dictations into particular apps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppProfile {
    /// App names, matched case-insensitively against the focused app's name.
    pub apps: Vec<String>,
    pub cleanup: CleanupMode,
    /// Style instructions for this app, added after the global ones.
    pub instructions: String,
    pub paste: PasteMode,
    /// Never record while this app has focus (password managers).
    pub block: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupMode {
    On,
    Off,
    /// Use the global setting. Also what an unknown value (from a newer version)
    /// loads as; serde wants that variant last.
    #[default]
    #[serde(other)]
    Inherit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteMode {
    Paste,
    /// Only copy to the clipboard.
    Copy,
    /// Use the global setting. Also what an unknown value loads as.
    #[default]
    #[serde(other)]
    Inherit,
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
            profiles: Vec::new(),
            // ⌥⇧Space: next to the dictation default ⌥Space. Carbon hot keys match
            // modifiers exactly, so the two never trigger each other.
            command_hotkey_key_code: 49,
            command_hotkey_modifiers: 2048 | 512,
            command_model: "sonnet".into(),
            use_api_key: false,
            live_preview: true,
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
    /// The first profile that lists `app`, if any. An unknown (empty) app matches none.
    pub fn profile_for(&self, app: &str) -> Option<&AppProfile> {
        let app = app.trim();
        if app.is_empty() {
            return None;
        }
        self.profiles.iter().find(|p| {
            p.apps
                .iter()
                .any(|a| a.trim().to_lowercase() == app.to_lowercase())
        })
    }

    /// The settings for one dictation into `app`: these, with its profile's
    /// overrides applied. The rest of the pipeline only ever sees the result, so
    /// a warm `claude` started with it matches the one cleanup wants.
    pub fn for_app(&self, app: &str) -> Config {
        let mut cfg = self.clone();
        let Some(p) = self.profile_for(app) else {
            return cfg;
        };
        match p.cleanup {
            CleanupMode::Inherit => {}
            CleanupMode::On => cfg.cleanup = true,
            CleanupMode::Off => cfg.cleanup = false,
        }
        let extra = p.instructions.trim();
        if !extra.is_empty() {
            let global = cfg.cleanup_instructions.trim();
            cfg.cleanup_instructions = if global.is_empty() {
                extra.to_string()
            } else {
                format!("{global}\n{extra}")
            };
        }
        match p.paste {
            PasteMode::Inherit => {}
            PasteMode::Paste => cfg.auto_paste = true,
            PasteMode::Copy => cfg.auto_paste = false,
        }
        cfg
    }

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
            profiles: vec![
                AppProfile {
                    apps: vec!["Slack".into()],
                    cleanup: CleanupMode::On,
                    instructions: "Terse, lowercase, casual.".into(),
                    paste: PasteMode::Inherit,
                    block: false,
                },
                AppProfile {
                    apps: vec!["Terminal".into(), "iTerm2".into()],
                    cleanup: CleanupMode::Off,
                    instructions: String::new(),
                    paste: PasteMode::Copy,
                    block: false,
                },
                AppProfile {
                    apps: vec!["1Password".into()],
                    block: true,
                    ..AppProfile::default()
                },
            ],
            command_hotkey_key_code: NO_HOTKEY,
            command_hotkey_modifiers: 0,
            command_model: "opus".into(),
            use_api_key: true,
            live_preview: false,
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
    fn unset_command_shortcut_round_trips() {
        let path = temp_path("no-command");
        let cfg = Config {
            command_hotkey_key_code: NO_HOTKEY,
            ..Config::default()
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).unwrap(), cfg);
        // An older config gets the default command shortcut and model.
        let old: Config = toml::from_str("hotkey_key_code = 40").unwrap();
        assert_eq!(old.command_hotkey_key_code, 49);
        assert_eq!(old.command_hotkey_modifiers, 2560);
        assert_eq!(old.command_model, "sonnet");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let cfg: Config = toml::from_str("old_setting = true\nsounds = false").unwrap();
        assert!(!cfg.sounds);
        let cfg: Config = serde_json::from_str("{\"future\": [1, 2], \"cleanup\": false}").unwrap();
        assert!(!cfg.cleanup);
    }

    #[test]
    fn profiles_round_trip_as_toml_array_of_tables() {
        let path = temp_path("profiles");
        let cfg = custom();
        cfg.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[profiles]]"), "{text}");
        assert!(text.contains("cleanup = \"off\""), "{text}");
        assert!(text.contains("paste = \"copy\""), "{text}");
        assert_eq!(Config::load_from(&path).unwrap().profiles, cfg.profiles);
    }

    #[test]
    fn older_config_without_profiles_loads() {
        let path = temp_path("older-profiles");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "cleanup = false\n[[replacements]]\nfrom = \"a\"\nto = \"b\"\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert!(cfg.profiles.is_empty());
        assert!(!cfg.cleanup);
        assert_eq!(cfg.replacements.len(), 1);
    }

    #[test]
    fn profile_fields_take_defaults_and_unknown_modes_inherit() {
        let cfg: Config = toml::from_str(
            "[[profiles]]\napps = [\"Mail\"]\n[[profiles]]\ncleanup = \"sometimes\"\npaste = \"type\"",
        )
        .unwrap();
        assert_eq!(cfg.profiles.len(), 2);
        assert_eq!(cfg.profiles[0].cleanup, CleanupMode::Inherit);
        assert_eq!(cfg.profiles[0].paste, PasteMode::Inherit);
        assert!(!cfg.profiles[0].block);
        assert_eq!(cfg.profiles[1].cleanup, CleanupMode::Inherit);
        assert_eq!(cfg.profiles[1].paste, PasteMode::Inherit);
        assert!(cfg.profiles[1].apps.is_empty());
        let cfg: Config = serde_json::from_str(
            r#"{"profiles": [{"apps": ["Slack"], "cleanup": "on", "paste": "paste", "block": true}]}"#,
        )
        .unwrap();
        let p = &cfg.profiles[0];
        assert_eq!(
            (p.cleanup, p.paste, p.block),
            (CleanupMode::On, PasteMode::Paste, true)
        );
    }

    #[test]
    fn profile_matches_app_name_case_insensitively() {
        let cfg = custom();
        assert_eq!(cfg.profile_for("slack").unwrap().apps, ["Slack"]);
        assert_eq!(cfg.profile_for(" ITERM2 ").unwrap().apps[0], "Terminal");
        assert!(cfg.profile_for("1password").unwrap().block);
        assert!(cfg.profile_for("Slack Beta").is_none());
        assert!(cfg.profile_for("").is_none());
        assert!(Config::default().profile_for("Slack").is_none());
    }

    #[test]
    fn empty_app_entries_never_match() {
        let cfg = Config {
            profiles: vec![AppProfile {
                apps: vec![" ".into()],
                block: true,
                ..AppProfile::default()
            }],
            ..Config::default()
        };
        assert!(cfg.profile_for("").is_none());
        assert!(cfg.profile_for(" ").is_none());
        assert!(cfg.profile_for("Notes").is_none());
    }

    #[test]
    fn first_matching_profile_wins() {
        let cfg = Config {
            profiles: vec![
                AppProfile {
                    apps: vec!["Mail".into()],
                    instructions: "Formal.".into(),
                    ..AppProfile::default()
                },
                AppProfile {
                    apps: vec!["mail".into()],
                    block: true,
                    ..AppProfile::default()
                },
            ],
            ..Config::default()
        };
        assert_eq!(cfg.profile_for("Mail").unwrap().instructions, "Formal.");
        assert_eq!(cfg.for_app("Mail").cleanup_instructions, "Formal.");
    }

    #[test]
    fn for_app_without_a_profile_changes_nothing() {
        let cfg = custom();
        assert_eq!(cfg.for_app("Notes"), cfg);
        assert_eq!(cfg.for_app(""), cfg);
        assert_eq!(Config::default().for_app("Slack"), Config::default());
    }

    #[test]
    fn for_app_applies_cleanup_mode() {
        let mut cfg = custom();
        cfg.cleanup = false;
        assert!(cfg.for_app("Slack").cleanup, "on overrides a global off");
        cfg.cleanup = true;
        assert!(
            !cfg.for_app("Terminal").cleanup,
            "off overrides a global on"
        );
        for global in [true, false] {
            cfg.cleanup = global;
            assert_eq!(cfg.for_app("1Password").cleanup, global, "inherit");
        }
    }

    #[test]
    fn for_app_appends_instructions_after_the_global_ones() {
        let mut cfg = custom();
        assert_eq!(
            cfg.for_app("Slack").cleanup_instructions,
            "No emoji.\nTerse, lowercase, casual."
        );
        cfg.cleanup_instructions = "  ".into();
        assert_eq!(
            cfg.for_app("Slack").cleanup_instructions,
            "Terse, lowercase, casual."
        );
        // A profile without instructions leaves the global ones alone.
        cfg.cleanup_instructions = "No emoji.".into();
        assert_eq!(cfg.for_app("Terminal").cleanup_instructions, "No emoji.");
    }

    #[test]
    fn for_app_applies_paste_mode() {
        let mut cfg = custom();
        cfg.auto_paste = true;
        assert!(!cfg.for_app("iTerm2").auto_paste);
        assert!(cfg.for_app("Slack").auto_paste);
        cfg.auto_paste = false;
        assert!(!cfg.for_app("Slack").auto_paste);
        cfg.profiles[0].paste = PasteMode::Paste;
        assert!(cfg.for_app("Slack").auto_paste);
    }

    #[test]
    fn for_app_leaves_other_settings_alone() {
        let cfg = custom();
        let slack = cfg.for_app("Slack");
        assert_eq!(
            slack,
            Config {
                cleanup: true,
                cleanup_instructions: slack.cleanup_instructions.clone(),
                ..cfg.clone()
            }
        );
        // The same app gives the same settings, so the warm claude still matches.
        assert_eq!(
            crate::cleanup::system_prompt(&cfg.for_app("SLACK")),
            crate::cleanup::system_prompt(&slack)
        );
    }
}
