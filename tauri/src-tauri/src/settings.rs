//! The Settings window: failed recordings, recent dictations, switches, keys and words.
//! It is a web view, so it costs memory only while it is open.

use crate::{log::log, store, State};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::GlobalShortcutExt;

const LABEL: &str = "settings";

pub fn show(app: &AppHandle) {
    let app = app.clone();
    // Creating a window from a menu handler can deadlock on Windows.
    std::thread::spawn(move || {
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.unminimize();
            let _ = window.set_focus();
            return;
        }
        let built = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("index.html".into()))
            .title("Whisper Desktop settings")
            .inner_size(560.0, 680.0)
            .min_inner_size(420.0, 400.0)
            .build();
        if let Err(error) = built {
            log!("settings window: {error}");
        }
    });
}

#[derive(serde::Serialize)]
pub struct Snapshot {
    version: String,
    polish: bool,
    type_text: bool,
    history: bool,
    login: bool,
    openrouter: bool,
    groq: bool,
    words: String,
    hotkey: String,
    mic: Option<String>,
    failed: Vec<store::Failed>,
    recent: Vec<store::Entry>,
}

#[tauri::command]
pub fn snapshot(app: AppHandle) -> Snapshot {
    let options = app.state::<State>().options.lock().unwrap().clone();
    Snapshot {
        version: app.package_info().version.to_string(),
        polish: options.polish,
        type_text: options.type_text,
        history: options.history,
        login: app.autolaunch().is_enabled().unwrap_or(false),
        openrouter: crate::keys::get(&app, "openrouter").is_some(),
        groq: crate::keys::get(&app, "groq").is_some(),
        words: store::terms(&app).join("\n"),
        hotkey: crate::readable(&options.hotkey),
        mic: options.mic.clone(),
        failed: store::failed(&app),
        recent: store::history(&app),
    }
}

#[tauri::command]
pub fn set_option(app: AppHandle, name: String, on: bool) {
    crate::set_option(&app, &name, on);
}

#[tauri::command]
pub fn microphones() -> Vec<String> {
    crate::audio::microphones()
}

/// An empty name follows the system's default.
#[tauri::command]
pub fn set_microphone(app: AppHandle, name: String) {
    let state = app.state::<State>();
    let mut options = state.options.lock().unwrap();
    options.mic = Some(name).filter(|n| !n.is_empty());
    store::save(&app, &options);
}

#[tauri::command]
pub fn set_shortcut(app: AppHandle, keys: String) -> Result<(), String> {
    crate::set_hotkey(&app, &keys)
}

/// Let go of the shortcut while a new one is being pressed.
#[tauri::command]
pub fn pause_shortcut(app: AppHandle, paused: bool) {
    let keys = app.state::<State>().options.lock().unwrap().hotkey.clone();
    let shortcuts = app.global_shortcut();
    let _ = if paused { shortcuts.unregister(keys.as_str()) } else { shortcuts.register(keys.as_str()) };
}

#[tauri::command]
pub fn save(app: AppHandle, openrouter: String, groq: String, words: String) -> Result<(), String> {
    crate::keys::save(&app, openrouter, groq)?;
    let terms: Vec<String> = words.lines().map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect();
    store::save_terms(&app, &terms)
}

/// Transcribes a kept recording onto the clipboard. Pasting would land in this window.
#[tauri::command]
pub async fn retry_recording(app: AppHandle, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let wav = store::read(&app, &id).ok_or("That recording is gone")?;
        let (text, _) = crate::transcribe_all(&app, &wav).map_err(|error| {
            log!("{error}");
            store::note(store::path(&app, &id).as_deref(), &error);
            error
        })?;
        if !text.is_empty() {
            copy(text.clone())?;
            store::remember(&app, &text);
        }
        store::discard(store::path(&app, &id));
        Ok(text)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn delete_recording(app: AppHandle, id: String) {
    store::discard(store::path(&app, &id));
}

#[tauri::command]
pub fn clear_recent(app: AppHandle) {
    store::clear_history(&app);
}

#[tauri::command]
pub fn copy(text: String) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(text))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_logs() {
    if let Some(dir) = crate::log::dir() {
        let opener = if cfg!(windows) { "explorer" } else { "open" };
        let _ = std::process::Command::new(opener).arg(dir).spawn();
    }
}
