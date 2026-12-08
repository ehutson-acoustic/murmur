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
}

pub struct History {
    entries: Vec<Entry>,
}

fn path() -> PathBuf {
    data_dir().join("history.jsonl")
}

impl History {
    pub fn load() -> Self {
        let entries = std::fs::read_to_string(path())
            .map(|text| {
                text.lines()
                    .filter_map(|l| serde_json::from_str(l).ok())
                    .collect()
            })
            .unwrap_or_default();
        Self { entries }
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
        std::fs::create_dir_all(data_dir())?;
        let mut f = OpenOptions::new().create(true).append(true).open(path())?;
        writeln!(f, "{}", serde_json::to_string(&entry)?)?;
        Ok(())
    }

    pub fn delete(&mut self, id: u64) -> Result<()> {
        self.entries.retain(|e| e.id != id);
        self.rewrite()
    }

    pub fn clear(&mut self) -> Result<()> {
        self.entries.clear();
        self.rewrite()
    }

    fn rewrite(&self) -> Result<()> {
        std::fs::create_dir_all(data_dir())?;
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&serde_json::to_string(e)?);
            out.push('\n');
        }
        let tmp = path().with_extension("jsonl.tmp");
        std::fs::write(&tmp, out)?;
        std::fs::rename(tmp, path())?;
        Ok(())
    }
}
