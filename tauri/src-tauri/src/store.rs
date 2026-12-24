//! What stays on disk: options, the dictionary, and recordings not yet delivered.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const KEPT_RECORDINGS: usize = 10;
const KEPT_BYTES: u64 = 100 * 1024 * 1024;
const KEPT_ENTRIES: usize = 20;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub polish: bool,
    pub type_text: bool,
    /// Remember recent dictations, so a misplaced one can be copied again.
    pub history: bool,
    /// The dictation shortcut, as the shortcut plugin spells it.
    pub hotkey: String,
    /// None follows the system's default microphone.
    pub mic: Option<String>,
    /// Where the status window was last dragged to, in screen pixels.
    pub window: Option<(i32, i32)>,
}

impl Default for Options {
    fn default() -> Self {
        Self { polish: false, type_text: false, history: true, hotkey: crate::HOTKEY.into(), mic: None, window: None }
    }
}

pub fn dir(app: &AppHandle) -> PathBuf {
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
        .filter(|path| path.extension().is_some_and(|e| e == "wav"))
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
            discard(Some(file.clone()));
        }
    }
    Some(path)
}

pub fn discard(path: Option<PathBuf>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path.with_extension("err"));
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

/// Why a recording was not delivered, kept beside it.
pub fn note(path: Option<&std::path::Path>, error: &str) {
    if let Some(path) = path {
        let short: String = error.chars().take(200).collect();
        let _ = std::fs::write(path.with_extension("err"), short);
    }
}

/// Ids are the digits of a file name, so a request cannot name another file.
pub fn path(app: &AppHandle, id: &str) -> Option<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(dir(app).join("recovery").join(format!("{id}.wav")))
}

pub fn read(app: &AppHandle, id: &str) -> Option<Vec<u8>> {
    std::fs::read(path(app, id)?).ok()
}

#[derive(Serialize)]
pub struct Failed {
    id: String,
    at: u64,
    seconds: f64,
    error: String,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Newest first. A young recording with no error is still being transcribed.
pub fn failed(app: &AppHandle) -> Vec<Failed> {
    recordings(app)
        .into_iter()
        .rev()
        .filter_map(|file| {
            let id = file.file_stem()?.to_str()?.to_string();
            let at: u64 = id.parse().ok()?;
            let error = std::fs::read_to_string(file.with_extension("err")).ok();
            if error.is_none() && now().saturating_sub(at) < 120_000 {
                return None;
            }
            let bytes = std::fs::metadata(&file).ok()?.len();
            Some(Failed {
                id,
                at,
                seconds: bytes.saturating_sub(44) as f64 / 32_000.0,
                error: error.unwrap_or_else(|| "Not delivered".into()),
            })
        })
        .collect()
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    at: u64,
    text: String,
}

/// Newest first.
pub fn history(app: &AppHandle) -> Vec<Entry> {
    std::fs::read(dir(app).join("history.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn remember(app: &AppHandle, text: &str) {
    if !app.state::<crate::State>().options.lock().unwrap().history {
        return;
    }
    let mut entries = history(app);
    entries.insert(0, Entry { at: now(), text: text.to_string() });
    entries.truncate(KEPT_ENTRIES);
    if let Ok(json) = serde_json::to_vec(&entries) {
        let _ = std::fs::write(dir(app).join("history.json"), json);
    }
}

pub fn clear_history(app: &AppHandle) {
    let _ = std::fs::remove_file(dir(app).join("history.json"));
}
