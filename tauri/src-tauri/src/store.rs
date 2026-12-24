//! What stays on disk: options, the dictionary, and recordings not yet delivered.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const KEPT_RECORDINGS: usize = 10;
const KEPT_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub polish: bool,
    pub type_text: bool,
    /// Where the status window was last dragged to, in screen pixels.
    pub window: Option<(i32, i32)>,
}

impl Default for Options {
    fn default() -> Self {
        Self { polish: false, type_text: false, window: None }
    }
}

fn dir(app: &AppHandle) -> PathBuf {
    let dir = app.path().app_data_dir().expect("app data folder");
    let _ = std::fs::create_dir_all(dir.join("recovery"));
    dir
}

pub fn load(app: &AppHandle) -> Options {
    std::fs::read(dir(app).join("options.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(app: &AppHandle, options: &Options) {
    if let Ok(json) = serde_json::to_vec_pretty(options) {
        let _ = std::fs::write(dir(app).join("options.json"), json);
    }
}

/// `dictionary.json`, in this app's folder or the Electron app's beside it.
pub fn terms(app: &AppHandle) -> Vec<String> {
    let own = dir(app);
    let electron = own.parent().map(|p| p.join("whisper-desktop"));
    [Some(own), electron]
        .into_iter()
        .flatten()
        .find_map(|d| std::fs::read(d.join("dictionary.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| serde_json::from_value(value["terms"].clone()).ok())
        .unwrap_or_default()
}

pub fn save_terms(app: &AppHandle, terms: &[String]) -> Result<(), String> {
    let json = serde_json::json!({ "terms": terms }).to_string();
    std::fs::write(dir(app).join("dictionary.json"), json).map_err(|e| e.to_string())
}

fn recordings(app: &AppHandle) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir(app).join("recovery"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort(); // named by time
    files
}

/// Writes the audio before anything can fail, and keeps only the newest few.
pub fn keep(app: &AppHandle, wav: &[u8]) -> Option<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis();
    let path = dir(app).join("recovery").join(format!("{now:015}.wav"));
    std::fs::write(&path, wav).ok()?;
    let files = recordings(app);
    // Newest first; the one just written is always kept.
    let mut total = 0;
    for (age, file) in files.iter().rev().enumerate() {
        total += std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        if age > 0 && (age >= KEPT_RECORDINGS || total > KEPT_BYTES) {
            let _ = std::fs::remove_file(file);
        }
    }
    Some(path)
}

pub fn discard(path: Option<PathBuf>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

/// The newest undelivered recording. Delivering it saves a fresh copy first.
pub fn last(app: &AppHandle) -> Option<Vec<u8>> {
    let path = recordings(app).pop()?;
    let wav = std::fs::read(&path).ok()?;
    discard(Some(path));
    Some(wav)
}
