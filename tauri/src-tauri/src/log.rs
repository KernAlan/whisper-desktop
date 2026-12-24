//! A two-week window of timings and errors. Dictated text is never written.

use chrono::{Duration, Local, NaiveDate};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const DAYS: i64 = 14;
const MAX_BYTES: u64 = 2 * 1024 * 1024; // per day

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    prune(&dir, Local::now().date_naive());
    let _ = DIR.set(dir);
}

pub fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

pub fn line(message: std::fmt::Arguments) {
    eprintln!("{message}");
    let Some(dir) = DIR.get() else { return };
    let now = Local::now();
    let path = dir.join(format!("{}.log", now.format("%Y-%m-%d")));
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        prune(dir, now.date_naive()); // a new day
    }
    if size < MAX_BYTES {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{} {message}", now.format("%H:%M:%S%.3f"));
        }
    }
}

fn prune(dir: &Path, today: NaiveDate) {
    let oldest = today - Duration::days(DAYS - 1);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let day = path
            .file_stem()
            .and_then(|s| NaiveDate::parse_from_str(s.to_str()?, "%Y-%m-%d").ok());
        if day.is_some_and(|d| d < oldest) {
            let _ = std::fs::remove_file(path);
        }
    }
}

macro_rules! log {
    ($($arg:tt)*) => { crate::log::line(format_args!($($arg)*)) };
}
pub(crate) use log;

#[cfg(test)]
mod tests {
    #[test]
    fn only_two_weeks_are_kept() {
        let dir = std::env::temp_dir().join(format!("wd-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["2026-01-01.log", "2026-01-02.log", "keep.txt"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        super::prune(&dir, chrono::NaiveDate::from_ymd_opt(2026, 1, 15).unwrap());
        assert!(!dir.join("2026-01-01.log").exists());
        assert!(dir.join("2026-01-02.log").exists() && dir.join("keep.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
