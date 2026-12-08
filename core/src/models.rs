//! whisper.cpp models: the ones on disk and the ones Murmur offers to download.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::config::models_dir;

/// Repository commit the models are downloaded from. Pinned so a moved branch or a
/// tampered upstream file cannot change what Murmur fetches; bump it together with
/// the hashes below (and in scripts/download-model.sh).
const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

fn base_url() -> String {
    format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}")
}

/// A model Murmur offers to download. `size` and `sha256` come from the Hugging Face
/// tree listing for `REVISION` (`lfs.size`, `lfs.oid`).
struct CatalogEntry {
    name: &'static str,
    description: &'static str,
    size: u64,
    sha256: &'static str,
}

const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        name: "large-v3-turbo-q5_0",
        description: "Best balance: accurate, fast on Apple silicon. ~550 MB",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    CatalogEntry {
        name: "large-v3-turbo",
        description: "Turbo at full precision. ~1.6 GB",
        size: 1_624_555_275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    },
    CatalogEntry {
        name: "small.en",
        description: "English only, faster, less accurate. ~470 MB",
        size: 487_614_201,
        sha256: "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
    },
    CatalogEntry {
        name: "small",
        description: "Multilingual, faster, less accurate. ~470 MB",
        size: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    },
    CatalogEntry {
        name: "base.en",
        description: "English only, fastest, least accurate. ~140 MB",
        size: 147_964_211,
        sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    },
    CatalogEntry {
        name: "base",
        description: "Multilingual, fastest, least accurate. ~140 MB",
        size: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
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
        .map(|m| info(m.name, m.description))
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
/// four times a second, then checks its SHA-256 before moving it into place. Blocks
/// until done.
pub fn download(name: &str, progress: impl Fn(u64, u64)) -> Result<PathBuf> {
    let entry = CATALOG
        .iter()
        .find(|m| m.name == name)
        .ok_or_else(|| anyhow!("unknown model {name}"))?;
    std::fs::create_dir_all(models_dir())?;
    let url = format!("{}/ggml-{name}.bin", base_url());
    let dest = file_for(name);
    let part = dest.with_extension("bin.part");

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
        progress(got, entry.size);
        std::thread::sleep(Duration::from_millis(250));
    };
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("download failed ({status})"));
    }
    // whisper.cpp parses this file in C++, so refuse anything that is not the pinned build.
    if let Err(e) = verify_sha256(&part, entry.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow!("model {name} failed its integrity check: {e}"));
    }
    std::fs::rename(&part, &dest)?;
    progress(entry.size, entry.size);
    Ok(dest)
}

/// Checks a file's SHA-256 with the system `shasum`, which streams it: a 1.6 GB model
/// never sits in memory, and no hashing crate is needed (macOS only, like `/usr/bin/curl`).
fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(anyhow!("shasum failed ({})", out.status));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let actual = stdout.split_whitespace().next().unwrap_or("");
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(anyhow!("expected SHA-256 {expected}, got {actual}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn temp_file(tag: &str, bytes: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("murmur-models-{}-{tag}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn verify_accepts_matching_hash() {
        let p = temp_file("ok", b"");
        assert!(verify_sha256(&p, EMPTY_SHA256).is_ok());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn verify_rejects_wrong_content() {
        let p = temp_file("bad", b"corrupted");
        let err = verify_sha256(&p, EMPTY_SHA256).unwrap_err().to_string();
        assert!(err.contains("expected SHA-256"), "{err}");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn catalog_entries_are_well_formed() {
        for m in CATALOG {
            assert_eq!(m.sha256.len(), 64, "{}", m.name);
            assert!(
                m.sha256.chars().all(|c| c.is_ascii_hexdigit()),
                "{}",
                m.name
            );
            assert!(m.size > 0, "{}", m.name);
        }
        assert!(base_url().contains(REVISION));
        assert_eq!(REVISION.len(), 40);
    }
}
