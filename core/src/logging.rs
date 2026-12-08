//! Minimal logging to stderr and `murmur.log` in the data folder. A GUI app has no
//! terminal, so the file is where problems show up.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::data_dir;

const MAX_LOG_BYTES: u64 = 1_000_000;

static FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();

pub fn log_path() -> std::path::PathBuf {
    data_dir().join("murmur.log")
}

fn file() -> &'static Mutex<Option<File>> {
    FILE.get_or_init(|| {
        let path = log_path();
        let _ = std::fs::create_dir_all(data_dir());
        // Start over when the log gets large.
        let truncate = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
        let f = OpenOptions::new()
            .create(true)
            .append(!truncate)
            .write(true)
            .truncate(truncate)
            .open(path)
            .ok();
        Mutex::new(f)
    })
}

pub fn write(msg: &str) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{}] {msg}", utc_time(secs));
    eprintln!("{line}");
    if let Some(f) = file().lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

/// `YYYY-MM-DD HH:MM:SSZ` without a date-time dependency.
fn utc_time(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days, Howard Hinnant's algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::logging::write(&format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_utc() {
        assert_eq!(super::utc_time(0), "1970-01-01 00:00:00Z");
        assert_eq!(super::utc_time(1_796_688_000), "2026-12-08 00:00:00Z");
    }
}
