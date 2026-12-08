//! whisper.cpp models: the ones on disk and the ones Murmur offers to download.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::config::models_dir;

const BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

/// (name, description). Sizes are approximate.
const CATALOG: &[(&str, &str)] = &[
    (
        "large-v3-turbo-q5_0",
        "Best balance: accurate, fast on Apple silicon. ~550 MB",
    ),
    ("large-v3-turbo", "Turbo at full precision. ~1.6 GB"),
    ("small.en", "English only, faster, less accurate. ~470 MB"),
    ("small", "Multilingual, faster, less accurate. ~470 MB"),
    ("base.en", "English only, fastest, least accurate. ~140 MB"),
    ("base", "Multilingual, fastest, least accurate. ~140 MB"),
];

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub installed: bool,
    pub size_bytes: u64,
}

pub fn file_for(name: &str) -> PathBuf {
    models_dir().join(format!("ggml-{name}.bin"))
}

/// The catalog, plus any other `ggml-*.bin` found in the models folder.
pub fn list() -> Vec<ModelInfo> {
    let mut out: Vec<ModelInfo> = CATALOG
        .iter()
        .map(|(name, desc)| info(name, desc))
        .collect();
    if let Ok(dir) = std::fs::read_dir(models_dir()) {
        for entry in dir.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(name) = file
                .strip_prefix("ggml-")
                .and_then(|s| s.strip_suffix(".bin"))
            else {
                continue;
            };
            if !out.iter().any(|m| m.name == name) {
                out.push(info(name, "Added by hand"));
            }
        }
    }
    out
}

fn info(name: &str, desc: &str) -> ModelInfo {
    let path = file_for(name);
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    ModelInfo {
        name: name.to_string(),
        description: desc.to_string(),
        installed: size > 0,
        size_bytes: size,
        path,
    }
}

/// Downloads a catalog model with curl, calling `progress(received, total)` about
/// four times a second. Blocks until done.
pub fn download(name: &str, progress: impl Fn(u64, u64)) -> Result<PathBuf> {
    if !CATALOG.iter().any(|(n, _)| *n == name) {
        return Err(anyhow!("unknown model {name}"));
    }
    std::fs::create_dir_all(models_dir())?;
    let url = format!("{BASE_URL}/ggml-{name}.bin");
    let dest = file_for(name);
    let part = dest.with_extension("bin.part");
    let total = content_length(&url).unwrap_or(0);

    let mut child = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--retry", "2", "-o"])
        .arg(&part)
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        progress(got, total);
        std::thread::sleep(Duration::from_millis(250));
    };
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("download failed ({status})"));
    }
    std::fs::rename(&part, &dest)?;
    let size = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    progress(size, size);
    Ok(dest)
}

/// Size of the file behind `url`, following redirects.
fn content_length(url: &str) -> Option<u64> {
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSIL", url])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .next_back()
}
