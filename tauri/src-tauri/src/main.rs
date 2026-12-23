// Hotkey, record, transcribe, paste. Nothing else yet.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod transcribe;

use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const HOTKEY: &str = "Alt+Shift+Space"; // differs from the Electron app, so both can run
const SERVICE: &str = "whisper-desktop-lite";

struct State {
    recording: Mutex<Option<audio::Recording>>,
    client: reqwest::blocking::Client,
}

/// Environment first (for testing), then the OS credential store.
fn key(name: &str) -> Option<String> {
    let env = format!("{}_API_KEY", name.to_uppercase());
    std::env::var(env)
        .ok()
        .or_else(|| keyring::Entry::new(SERVICE, name).ok()?.get_password().ok())
        .filter(|value| !value.is_empty())
}

#[tauri::command]
fn save_keys(openrouter: String, groq: String) -> Result<(), String> {
    for (name, value) in [("openrouter", openrouter), ("groq", groq)] {
        if value.trim().is_empty() {
            continue;
        }
        keyring::Entry::new(SERVICE, name)
            .and_then(|entry| entry.set_password(value.trim()))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn status(app: &AppHandle, title: &str) {
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!("Whisper Lite: {title}")));
        // The macOS menu bar can show text beside the icon; Windows ignores it.
        let _ = tray.set_title(Some(if title == "Ready" { "" } else { title }));
    }
    eprintln!("{title}");
}

fn show_keys(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("keys") {
        let _ = window.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, "keys", WebviewUrl::App("index.html".into()))
        .title("Whisper Lite keys")
        .inner_size(420.0, 260.0)
        .build();
}

/// A modifier still held from the hotkey would turn Ctrl+V into another shortcut.
/// Also reports the window class the paste is going to.
#[cfg(windows)]
fn ready_to_paste() -> String {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
    let held = || [0x10, 0x11, 0x12, 0x5B].iter().any(|&k| unsafe { GetAsyncKeyState(k) } < 0);
    let started = Instant::now();
    while held() && started.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(GetForegroundWindow(), name.as_mut_ptr(), 128) };
    format!(
        "window {} after {} ms wait",
        String::from_utf16_lossy(&name[..length.max(0) as usize]),
        started.elapsed().as_millis()
    )
}

#[cfg(not(windows))]
fn ready_to_paste() -> String {
    "the focused window".into()
}

fn paste(text: &str) -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let previous = clipboard.get_text().ok();
    clipboard.set_text(text).map_err(|e| e.to_string())?;

    // Raw key codes for V: no keyboard-layout lookup.
    #[cfg(target_os = "macos")]
    let (modifier, v) = (Key::Meta, Key::Other(9));
    #[cfg(not(target_os = "macos"))]
    let (modifier, v) = (Key::Control, Key::Other(0x56));

    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
    enigo.key(modifier, Direction::Press).map_err(|e| e.to_string())?;
    let pressed = enigo.key(v, Direction::Click);
    let _ = enigo.key(modifier, Direction::Release);
    pressed.map_err(|e| e.to_string())?;

    if let Some(previous) = previous {
        std::thread::sleep(Duration::from_millis(500));
        let _ = clipboard.set_text(previous);
    }
    Ok(())
}

fn toggle(app: &AppHandle) {
    let state = app.state::<State>();
    let mut slot = state.recording.lock().unwrap();
    let Some(recording) = slot.take() else {
        match audio::Recording::start() {
            Ok(recording) => {
                *slot = Some(recording);
                status(app, "Listening");
            }
            Err(error) => status(app, &error),
        }
        return;
    };
    drop(slot);
    status(app, "Working");
    let app = app.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        let result = recording.finish().and_then(|wav| {
            let state = app.state::<State>();
            transcribe::transcribe(
                &state.client,
                &wav,
                key("openrouter").as_deref(),
                key("groq").as_deref(),
            )
        });
        match result {
            Ok((text, model)) => {
                eprintln!("{model} {} ms", started.elapsed().as_millis());
                if text.is_empty() {
                    status(&app, "Ready");
                    return;
                }
                let target = ready_to_paste();
                eprintln!("pasting {} characters into {target}", text.len());
                let handle = app.clone();
                // macOS input APIs must run on the main thread.
                let _ = app.run_on_main_thread(move || match paste(&text) {
                    Ok(()) => status(&handle, "Ready"),
                    Err(error) => status(&handle, &error),
                });
            }
            Err(error) => status(&app, &error),
        }
    });
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_keys(app)))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, event| {
                    if event.state() == ShortcutState::Pressed {
                        toggle(app);
                    }
                })
                .build(),
        )
        .manage(State {
            recording: Mutex::new(None),
            client: transcribe::client(),
        })
        .invoke_handler(tauri::generate_handler![save_keys])
        .setup(|app| {
            let keys = MenuItem::with_id(app, "keys", "API keys…", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&Menu::with_items(app, &[&keys, &quit])?)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "keys" => show_keys(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            app.global_shortcut().register(HOTKEY)?;
            status(app.handle(), "Ready");
            if key("openrouter").is_none() && key("groq").is_none() {
                show_keys(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start");

    // Closing the keys window must not quit a tray app.
    app.run(|_, event| {
        if let RunEvent::ExitRequested { code: None, api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(test)]
mod live {
    /// Needs a real microphone, keys in the environment and WD_TEST_WAV.
    #[test]
    #[ignore]
    fn microphone_keys_and_transcription() {
        let recording = crate::audio::Recording::start().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let captured = recording.finish().unwrap();
        println!("captured {} bytes from the microphone", captured.len());
        assert!(captured.len() > 32_000);

        crate::save_keys(crate::key("openrouter").unwrap(), crate::key("groq").unwrap()).unwrap();
        let wav = std::fs::read(std::env::var("WD_TEST_WAV").unwrap()).unwrap();
        let client = crate::transcribe::client();
        let started = std::time::Instant::now();
        let openrouter = crate::key("openrouter");
        let result = crate::transcribe::transcribe(&client, &wav, openrouter.as_deref(), None);
        println!("{result:?} in {} ms", started.elapsed().as_millis());
        assert!(result.is_ok());
    }
}
