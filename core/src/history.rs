//! Past dictations, one JSON object per line in `history.jsonl`, oldest first.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::config::data_dir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Unix time in milliseconds; also the entry's id.
    pub id: u64,
    /// The app that had focus when recording started.
    pub app: String,
    /// What whisper heard.
    pub raw: String,
    /// What was pasted (cleaned, or the raw text when cleanup was off or failed).
    pub text: String,
    pub cleaned: bool,
    pub pasted: bool,
    pub audio_secs: f32,
    /// Seconds from letting go of the hotkey to the paste.
    pub processing_secs: f32,
    /// A voice command: `raw` is the spoken instruction and `text` Claude's result,
    /// which replaced the selection. Left out of the file for dictations, so older
    /// lines (without it) and newer ones read the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command: bool,
}

pub struct History {
    path: PathBuf,
    entries: Vec<Entry>,
}

fn default_path() -> PathBuf {
    data_dir().join("history.jsonl")
}

impl History {
    pub fn load() -> Self {
        Self::load_from(default_path())
    }

    /// Loads the history stored at `path` (tests use a temp folder).
    fn load_from(path: PathBuf) -> Self {
        let entries = std::fs::read_to_string(&path)
            .map(|text| {
                text.lines()
                    .filter_map(|l| serde_json::from_str(l).ok())
                    .collect()
            })
            .unwrap_or_default();
        Self { path, entries }
    }

    /// Newest first.
    pub fn recent(&self, limit: usize) -> Vec<Entry> {
        self.entries.iter().rev().take(limit).cloned().collect()
    }

    pub fn add(&mut self, entry: Entry, keep: usize) -> Result<()> {
        if keep == 0 {
            return Ok(());
        }
        self.entries.push(entry.clone());
        if self.entries.len() > keep {
            let excess = self.entries.len() - keep;
            self.entries.drain(..excess);
            return self.rewrite();
        }
        self.create_parent()?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(&entry)?)?;
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<Entry> {
        self.entries.iter().find(|e| e.id == id).cloned()
    }

    /// Replaces the entry with the same id. Returns false (and writes nothing) if
    /// it is gone, e.g. deleted while a re-clean was running.
    pub fn update(&mut self, entry: Entry) -> Result<bool> {
        let Some(slot) = self.entries.iter_mut().find(|e| e.id == entry.id) else {
            return Ok(false);
        };
        *slot = entry;
        self.rewrite()?;
        Ok(true)
    }

    pub fn delete(&mut self, id: u64) -> Result<()> {
        self.entries.retain(|e| e.id != id);
        self.rewrite()
    }

    pub fn clear(&mut self) -> Result<()> {
        self.entries.clear();
        self.rewrite()
    }

    fn create_parent(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    fn rewrite(&self) -> Result<()> {
        self.create_parent()?;
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&serde_json::to_string(e)?);
            out.push('\n');
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, out)?;
        std::fs::rename(tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("history.jsonl")
    }

    fn entry(id: u64) -> Entry {
        Entry {
            id,
            app: "Notes".into(),
            raw: format!("raw {id}"),
            text: format!("text {id}"),
            cleaned: true,
            pasted: true,
            audio_secs: 1.5,
            processing_secs: 0.5,
            command: false,
        }
    }

    fn ids(h: &History) -> Vec<u64> {
        h.recent(100).iter().map(|e| e.id).collect()
    }

    #[test]
    fn add_returns_newest_first() {
        let mut h = History::load_from(temp_path("add"));
        h.add(entry(1), 10).unwrap();
        h.add(entry(2), 10).unwrap();
        assert_eq!(ids(&h), [2, 1]);
        assert_eq!(h.recent(1).len(), 1);
    }

    #[test]
    fn add_trims_to_the_limit() {
        let path = temp_path("trim");
        let mut h = History::load_from(path.clone());
        for id in 1..=5 {
            h.add(entry(id), 3).unwrap();
        }
        assert_eq!(ids(&h), [5, 4, 3]);
        assert_eq!(ids(&History::load_from(path)), [5, 4, 3]);
    }

    #[test]
    fn keep_zero_stores_nothing() {
        let path = temp_path("zero");
        let mut h = History::load_from(path.clone());
        h.add(entry(1), 0).unwrap();
        assert!(ids(&h).is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn delete_and_clear() {
        let path = temp_path("delete");
        let mut h = History::load_from(path.clone());
        for id in 1..=3 {
            h.add(entry(id), 10).unwrap();
        }
        h.delete(2).unwrap();
        assert_eq!(ids(&h), [3, 1]);
        assert_eq!(ids(&History::load_from(path.clone())), [3, 1]);
        h.clear().unwrap();
        assert!(ids(&h).is_empty());
        assert!(ids(&History::load_from(path)).is_empty());
    }

    #[test]
    fn update_replaces_in_place_and_persists() {
        let path = temp_path("update");
        let mut h = History::load_from(path.clone());
        for id in 1..=3 {
            h.add(entry(id), 10).unwrap();
        }
        let mut changed = h.get(2).unwrap();
        changed.text = "new text".into();
        assert!(h.update(changed).unwrap());
        assert_eq!(ids(&h), [3, 2, 1]);
        for hist in [h, History::load_from(path.clone())] {
            assert_eq!(hist.get(2).unwrap().text, "new text");
            assert_eq!(hist.get(2).unwrap().raw, "raw 2");
            assert_eq!(hist.get(1).unwrap().text, "text 1");
        }
        assert!(!path.with_extension("jsonl.tmp").exists());
    }

    #[test]
    fn update_of_a_missing_entry_changes_nothing() {
        let path = temp_path("update-missing");
        let mut h = History::load_from(path.clone());
        h.add(entry(1), 10).unwrap();
        assert!(!h.update(entry(9)).unwrap());
        assert_eq!(ids(&h), [1]);
        assert_eq!(ids(&History::load_from(path)), [1]);
    }

    #[test]
    fn reload_round_trips_and_skips_bad_lines() {
        let path = temp_path("reload");
        let mut h = History::load_from(path.clone());
        h.add(entry(1), 10).unwrap();
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "not json").unwrap();
        drop(f);
        h.add(entry(2), 10).unwrap();
        let loaded = History::load_from(path);
        assert_eq!(ids(&loaded), [2, 1]);
        let e = &loaded.recent(1)[0];
        assert_eq!((e.app.as_str(), e.text.as_str()), ("Notes", "text 2"));
    }

    #[test]
    fn command_flag_round_trips_and_old_lines_load() {
        let path = temp_path("command");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A line written before commands existed.
        let old = r#"{"id":1,"app":"Notes","raw":"r","text":"t","cleaned":true,"pasted":true,"audio_secs":1.0,"processing_secs":0.5}"#;
        std::fs::write(&path, format!("{old}\n")).unwrap();
        let mut h = History::load_from(path.clone());
        assert!(!h.get(1).unwrap().command);
        h.add(
            Entry {
                command: true,
                ..entry(2)
            },
            10,
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], old);
        let dictation = serde_json::to_string(&entry(3)).unwrap();
        assert!(!dictation.contains("command"), "{dictation}");
        assert!(lines[1].contains(r#""command":true"#), "{}", lines[1]);
        let loaded = History::load_from(path);
        assert!(loaded.get(2).unwrap().command);
        assert!(!loaded.get(1).unwrap().command);
    }

    #[test]
    fn missing_file_is_empty() {
        assert!(ids(&History::load_from(temp_path("missing"))).is_empty());
    }
}
