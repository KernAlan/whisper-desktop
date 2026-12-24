// Hotkey, record, transcribe, paste. Nothing else yet.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod log;
mod overlay;
mod polish;
mod store;
mod transcribe;
mod update;

use crate::log::log;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri_plugin_autostart::ManagerExt;
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, ShortcutState};

const HOTKEY: &str = "CommandOrControl+Shift+Space";
const SERVICE: &str = "whisper-desktop";

struct State {
    recording: Mutex<Option<audio::Recording>>,
    client: reqwest::blocking::Client,
    options: Mutex<store::Options>,
    turn: Mutex<u64>,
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
fn words(app: AppHandle) -> String {
    store::terms(&app).join("\n")
}

#[tauri::command]
fn save_words(app: AppHandle, words: String) -> Result<(), String> {
    let terms: Vec<String> = words.lines().map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect();
    store::save_terms(&app, &terms)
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
    show(app, title, "");
}

fn show(app: &AppHandle, title: &str, text: &str) {
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!("Whisper Desktop: {title}")));
    }
    show_status(app, title, text);
    log!("{title}");
}

/// The status window appears while listening or working and briefly afterwards.
fn show_status(app: &AppHandle, title: &str, text: &str) {
    let state = app.state::<State>();
    let turn = {
        let mut turn = state.turn.lock().unwrap();
        *turn += 1;
        *turn
    };
    overlay::set(app, title, text);
    // "Inserted" and errors close themselves.
    let linger = match title {
        "Ready" | "Listening" | "Transcribing" | "Cleaning up" => return,
        "Inserted" => Duration::from_millis(900),
        _ => Duration::from_secs(8),
    };
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(linger);
        if *app.state::<State>().turn.lock().unwrap() == turn {
            status(&app, "Ready");
        }
    });
}

/// Feeds the sound bars until the recording ends.
fn meter(levels: impl Fn() -> Option<[f32; audio::BARS]> + Send + 'static) {
    std::thread::spawn(move || {
        while let Some(peaks) = levels() {
            overlay::levels(peaks);
            std::thread::sleep(Duration::from_millis(33));
        }
    });
}

/// Delivers the newest kept recording.
fn retry(app: &AppHandle) {
    match store::last(app) {
        // A short pause lets focus return to the app being typed in.
        Some(wav) => {
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                deliver(&app, wav);
            });
        }
        None => status(app, "Nothing to retry"),
    }
}

fn show_keys(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("keys") {
        let _ = window.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, "keys", WebviewUrl::App("index.html".into()))
        .title("Whisper Desktop settings")
        .inner_size(420.0, 520.0)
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

fn insert(text: &str, type_it: bool) -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    // For apps that refuse a paste: send the characters, never touch the clipboard.
    if type_it {
        let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
        return enigo.text(text).map_err(|e| e.to_string());
    }
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let previous = clipboard.get_text().ok();
    // A copied picture is restored too.
    let picture = if previous.is_none() { clipboard.get_image().ok() } else { None };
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
    // On failure the text stays on the clipboard for a manual paste.
    pressed.map_err(|e| e.to_string())?;

    if let Some(previous) = previous {
        std::thread::sleep(Duration::from_millis(500));
        let _ = clipboard.set_text(previous);
    } else if let Some(picture) = picture {
        std::thread::sleep(Duration::from_millis(500));
        let _ = clipboard.set_image(picture);
    }
    Ok(())
}

/// Opens the connection while you talk, so stopping does not pay for it.
fn warm(state: &State) {
    let client = state.client.clone();
    std::thread::spawn(move || {
        let _ = client.head("https://openrouter.ai/").timeout(Duration::from_secs(3)).send();
    });
}

/// Escape cancels, and is only taken from other apps while recording.
fn escape(app: &AppHandle, on: bool) {
    // From another thread: the shortcut handler holds the plugin's lock.
    let app = app.clone();
    std::thread::spawn(move || {
        let shortcuts = app.global_shortcut();
        let _ = if on { shortcuts.register("Escape") } else { shortcuts.unregister("Escape") };
    });
}

fn cancel(app: &AppHandle) {
    let recording = app.state::<State>().recording.lock().unwrap().take();
    if let Some(recording) = recording {
        let _ = recording.finish();
    }
    escape(app, false);
    status(app, "Ready");
}

fn toggle(app: &AppHandle) {
    let state = app.state::<State>();
    let mut slot = state.recording.lock().unwrap();
    let Some(recording) = slot.take() else {
        warm(&state);
        let asked = Instant::now();
        match audio::Recording::start() {
            Ok(recording) => {
                log!("mic open in {} ms", asked.elapsed().as_millis());
                let levels = recording.meter();
                *slot = Some(recording);
                escape(app, true);
                status(app, "Listening");
                meter(levels);
            }
            Err(error) => status(app, &error),
        }
        return;
    };
    drop(slot);
    escape(app, false);
    match recording.finish() {
        // Under 0.3 s is an accidental double press.
        Ok(wav) if wav.len() < 44 + 9_600 => status(app, "Ready"),
        Ok(wav) => deliver(app, wav),
        Err(error) => status(app, &error),
    }
}

/// Audio to text at the cursor. The audio is kept on disk until the text lands.
fn deliver(app: &AppHandle, wav: Vec<u8>) {
    status(app, "Transcribing");
    let app = app.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        let state = app.state::<State>();
        let options = state.options.lock().unwrap().clone();
        let terms = store::terms(&app);
        let (openrouter, groq) = (key("openrouter"), key("groq"));
        let saved = store::keep(&app, &wav);
        log!("recorded {:.1} s", wav.len() as f64 / 32_000.0);
        let mut parts = Vec::new();
        for piece in audio::split(&wav) {
            match transcribe::transcribe(&state.client, &piece, &terms, openrouter.as_deref(), groq.as_deref()) {
                Ok((text, model)) => {
                    log!("{model} {} ms", started.elapsed().as_millis());
                    parts.push(text);
                }
                Err(error) => {
                    log!("{error}");
                    status(&app, "Failed: use Retry in the tray");
                    return;
                }
            }
        }
        let mut text = parts.join(" ").trim().to_string();
        if let (true, Some(key)) = (options.polish, groq.as_deref()) {
            if !text.is_empty() {
                status(&app, "Cleaning up");
                text = polish::polish(&state.client, key, &text, &terms);
            }
        }
        if text.is_empty() {
            store::discard(saved);
            status(&app, "Ready");
            return;
        }
        let target = ready_to_paste();
        log!("inserting {} characters into {target}", text.len());
        let handle = app.clone();
        // macOS input APIs must run on the main thread.
        let _ = app.run_on_main_thread(move || match insert(&text, options.type_text) {
            Ok(()) => {
                // Includes the pause before the clipboard is put back.
                log!("delivered {} ms after stop", started.elapsed().as_millis());
                store::discard(saved);
                show(&handle, "Inserted", &text);
            }
            Err(error) => status(&handle, &error),
        });
    });
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_keys(app)))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if shortcut.key == Code::Escape {
                        cancel(app);
                    } else {
                        toggle(app);
                    }
                })
                .build(),
        )
        .manage(State {
            recording: Mutex::new(None),
            client: transcribe::client(),
            options: Mutex::new(Default::default()),
            turn: Default::default(),
        })
        .plugin(tauri_plugin_autostart::init(Default::default(), None))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![save_keys, words, save_words])
        .setup(|app| {
            log::init(app.path().app_data_dir()?.join("logs"));
            log!("Whisper Desktop {}", app.package_info().version);
            // No Dock icon, and showing the overlay must not activate the app.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let options = store::load(app.handle());
            *app.state::<State>().options.lock().unwrap() = options.clone();
            let check = |id: &str, label: &str, on: bool| {
                CheckMenuItem::with_id(app, id, label, true, on, None::<&str>)
            };
            let polish = check("polish", "Clean up punctuation", options.polish)?;
            let typing = check("type", "Type instead of paste", options.type_text)?;
            let login = check("login", "Start at login", app.autolaunch().is_enabled().unwrap_or(false))?;
            let retry_item = MenuItem::with_id(app, "retry", "Retry last failed recording", true, None::<&str>)?;
            let keys = MenuItem::with_id(app, "keys", "Keys and words\u{2026}", true, None::<&str>)?;
            let updates = MenuItem::with_id(app, "update", "Check for updates", true, None::<&str>)?;
            let logs = MenuItem::with_id(app, "logs", "Open logs", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&Menu::with_items(app, &[&retry_item, &polish, &typing, &login, &keys, &updates, &logs, &quit])?)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "retry" => retry(app),
                    "polish" | "type" => {
                        let state = app.state::<State>();
                        let mut options = state.options.lock().unwrap();
                        options.polish = polish.is_checked().unwrap_or(true);
                        options.type_text = typing.is_checked().unwrap_or(false);
                        store::save(app, &options);
                    }
                    "login" => {
                        let manager = app.autolaunch();
                        let _ = if login.is_checked().unwrap_or(false) {
                            manager.enable()
                        } else {
                            manager.disable()
                        };
                    }
                    "keys" => show_keys(app),
                    "update" => update::check(app, true),
                    "logs" => {
                        if let Some(dir) = log::dir() {
                            let opener = if cfg!(windows) { "explorer" } else { "open" };
                            let _ = std::process::Command::new(opener).arg(dir).spawn();
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            update::watch(app.handle());
            // Another program may hold the hotkey; say so instead of quitting.
            match app.global_shortcut().register(HOTKEY) {
                Ok(()) => status(app.handle(), "Ready"),
                Err(_) => status(app.handle(), "Another app is using the hotkey. Close it, then reopen."),
            }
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
