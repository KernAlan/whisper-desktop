// Hotkey, record, transcribe, paste. Nothing else yet.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod log;
mod overlay;
mod polish;
mod settings;
mod store;
mod transcribe;
mod update;

use crate::log::log;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri_plugin_autostart::ManagerExt;
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, ShortcutState};

pub(crate) const HOTKEY: &str = "CommandOrControl+Shift+Space";
/// Shown in place of "Inserted" when the first-choice model failed.
pub(crate) const BACKUP: &str = "Inserted · backup model";
const SERVICE: &str = "whisper-desktop";

struct State {
    recording: Mutex<Option<audio::Recording>>,
    client: reqwest::blocking::Client,
    options: Mutex<store::Options>,
    turn: Mutex<u64>,
    /// When the hotkey started the recording now running, to tell a hold from a tap.
    held: Mutex<Option<Instant>>,
}

/// Each key is read from the credential store once per run, found or not. macOS may ask
/// for a password on every read, and the settings window asks for the keys every 1.5 s.
static KEYS: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());

fn key(name: &str) -> Option<String> {
    key_or(name, || read_key(name))
}

fn key_or(name: &str, read: impl FnOnce() -> Option<String>) -> Option<String> {
    KEYS.lock().unwrap().entry(name.to_string()).or_insert_with(read).clone()
}

/// Environment first (for testing), then the OS credential store.
fn read_key(name: &str) -> Option<String> {
    let env = format!("{}_API_KEY", name.to_uppercase());
    std::env::var(env)
        .ok()
        .or_else(|| keyring::Entry::new(SERVICE, name).ok()?.get_password().ok())
        .filter(|value| !value.is_empty())
}

fn save_keys(openrouter: String, groq: String) -> Result<(), String> {
    for (name, value) in [("openrouter", openrouter), ("groq", groq)] {
        if value.trim().is_empty() {
            continue;
        }
        keyring::Entry::new(SERVICE, name)
            .and_then(|entry| entry.set_password(value.trim()))
            .map_err(|e| e.to_string())?;
        KEYS.lock().unwrap().insert(name.to_string(), Some(value.trim().to_string()));
    }
    Ok(())
}

fn status(app: &AppHandle, title: &str) {
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!("Whisper Desktop: {title}")));
    }
    show_status(app, title);
    log!("{title}");
}

/// The status window appears while listening or working and briefly afterwards.
fn show_status(app: &AppHandle, title: &str) {
    let state = app.state::<State>();
    let turn = {
        let mut turn = state.turn.lock().unwrap();
        *turn += 1;
        *turn
    };
    overlay::set(app, title);
    // "Inserted" and errors close themselves.
    let linger = match title {
        "Ready" | "Listening" | "Transcribing" | "Cleaning up" => return,
        "Inserted" => Duration::from_millis(900),
        BACKUP => Duration::from_millis(3000),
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

/// Feeds the sound bars, and ends a recording that cannot go on.
fn meter(app: &AppHandle, mut read: impl FnMut() -> Option<audio::Level> + Send + 'static) {
    let app = app.clone();
    std::thread::spawn(move || {
        while let Some(level) = read() {
            overlay::levels(level.peaks, level.warning);
            if let Some(reason) = level.ended {
                log!("recording ended: {reason}");
                stop(&app);
                return;
            }
            std::thread::sleep(Duration::from_millis(33));
        }
    });
}

/// "CommandOrControl+Shift+KeyD" as a person reads it.
fn readable(hotkey: &str) -> String {
    let mac = cfg!(target_os = "macos");
    hotkey
        .split('+')
        .map(|part| match part {
            "CommandOrControl" => if mac { "Cmd" } else { "Ctrl" },
            "Control" => "Ctrl",
            "Super" => if mac { "Cmd" } else { "Win" },
            "Alt" if mac => "Option",
            key => key.strip_prefix("Key").or_else(|| key.strip_prefix("Digit")).unwrap_or(key),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Takes the new shortcut, or keeps the old one and says why.
fn set_hotkey(app: &AppHandle, wanted: &str) -> Result<(), String> {
    let shortcuts = app.global_shortcut();
    let state = app.state::<State>();
    let old = state.options.lock().unwrap().hotkey.clone();
    let _ = shortcuts.unregister(old.as_str());
    if let Err(error) = shortcuts.register(wanted) {
        log!("hotkey {wanted}: {error}");
        let _ = shortcuts.register(old.as_str());
        return Err("Windows or another app is already using that shortcut".into());
    }
    overlay::hotkey(readable(wanted));
    let mut options = state.options.lock().unwrap();
    options.hotkey = wanted.to_string();
    store::save(app, &options);
    Ok(())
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

/// The tray's check marks, kept in step with the Settings window.
struct Toggles {
    polish: CheckMenuItem<tauri::Wry>,
    typing: CheckMenuItem<tauri::Wry>,
    login: CheckMenuItem<tauri::Wry>,
}

fn set_option(app: &AppHandle, name: &str, on: bool) {
    let toggles = app.state::<Toggles>();
    if name == "login" {
        let manager = app.autolaunch();
        let _ = if on { manager.enable() } else { manager.disable() };
        let _ = toggles.login.set_checked(manager.is_enabled().unwrap_or(false));
        return;
    }
    let state = app.state::<State>();
    let mut options = state.options.lock().unwrap();
    match name {
        "polish" => options.polish = on,
        "type_text" => options.type_text = on,
        "history" => options.history = on,
        _ => return,
    }
    store::save(app, &options);
    let _ = toggles.polish.set_checked(options.polish);
    let _ = toggles.typing.set_checked(options.type_text);
    if name == "history" && !on {
        store::clear_history(app);
    }
}

/// Audio to final text, piece by piece.
/// Also says whether a backup stood in for the first choice.
fn transcribe_all(app: &AppHandle, wav: &[u8]) -> Result<(String, bool), String> {
    let mut backup = false;
    let started = Instant::now();
    let state = app.state::<State>();
    let polish_on = state.options.lock().unwrap().polish;
    let terms = store::terms(app);
    let (openrouter, groq) = (key("openrouter"), key("groq"));
    let mut parts = Vec::new();
    for piece in audio::split(wav) {
        let (text, model) = transcribe::transcribe(&state.client, &piece, &terms, openrouter.as_deref(), groq.as_deref())?;
        log!("{model} {} ms", started.elapsed().as_millis());
        // With no OpenRouter key, Groq is the first choice, not a backup.
        backup |= openrouter.is_some() && model != transcribe::PRIMARY;
        parts.push(text);
    }
    let mut text = parts.join(" ").trim().to_string();
    if let (true, Some(key)) = (polish_on, groq.as_deref()) {
        if !text.is_empty() {
            status(app, "Cleaning up");
            text = polish::polish(&state.client, key, &text, &terms);
        }
    }
    Ok((text, backup))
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

/// A tap starts and a second tap stops. Holding the key stops on release.
fn pressed(app: &AppHandle) {
    let state = app.state::<State>();
    if state.recording.lock().unwrap().is_some() {
        stop(app);
    } else if start(app) {
        *state.held.lock().unwrap() = Some(Instant::now());
    }
}

fn released(app: &AppHandle) {
    let held = app.state::<State>().held.lock().unwrap().take();
    if held.is_some_and(|since| since.elapsed() > Duration::from_millis(600)) {
        stop(app);
    }
}

fn start(app: &AppHandle) -> bool {
    let state = app.state::<State>();
    let mut slot = state.recording.lock().unwrap();
    warm(&state);
    let microphone = state.options.lock().unwrap().mic.clone();
    let asked = Instant::now();
    match audio::Recording::start(microphone) {
        Ok(recording) => {
            log!("mic open in {} ms", asked.elapsed().as_millis());
            let levels = recording.meter();
            *slot = Some(recording);
            drop(slot);
            escape(app, true);
            status(app, "Listening");
            meter(app, levels);
            true
        }
        Err(error) => {
            status(app, &error);
            false
        }
    }
}

fn stop(app: &AppHandle) {
    let state = app.state::<State>();
    state.held.lock().unwrap().take();
    let Some(recording) = state.recording.lock().unwrap().take() else {
        return;
    };
    escape(app, false);
    match recording.finish() {
        // Under 0.3 s is an accidental double press.
        Ok(wav) if wav.len() < 44 + 9_600 => status(app, "Ready"),
        Ok(wav) if audio::is_silent(&wav) => {
            // Kept all the same, in case the microphone is only very quiet.
            let why = "I heard nothing. Check your mic.";
            store::note(store::keep(app, &wav).as_deref(), why);
            status(app, why);
        }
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
        let saved = store::keep(&app, &wav);
        log!("recorded {:.1} s", wav.len() as f64 / 32_000.0);
        let (text, backup) = match transcribe_all(&app, &wav) {
            Ok(done) => done,
            Err(error) => {
                log!("{error}");
                store::note(saved.as_deref(), &error);
                status(&app, "Failed. Open Settings from the tray to retry.");
                return;
            }
        };
        if text.is_empty() {
            store::discard(saved);
            status(&app, "Ready");
            return;
        }
        // Remembered before pasting, so it can be copied if it lands wrong.
        store::remember(&app, &text);
        let type_it = app.state::<State>().options.lock().unwrap().type_text;
        let target = ready_to_paste();
        log!("inserting {} characters into {target}", text.len());
        let handle = app.clone();
        // macOS input APIs must run on the main thread.
        let _ = app.run_on_main_thread(move || match insert(&text, type_it) {
            Ok(()) => {
                // Includes the pause before the clipboard is put back.
                log!("delivered {} ms after stop", started.elapsed().as_millis());
                store::discard(saved);
                status(&handle, if backup { BACKUP } else { "Inserted" });
            }
            Err(error) => {
                store::note(saved.as_deref(), &error);
                status(&handle, &error);
            }
        });
    });
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| settings::show(app)))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let down = event.state() == ShortcutState::Pressed;
                    if shortcut.key == Code::Escape {
                        if down {
                            cancel(app);
                        }
                    } else if down {
                        pressed(app);
                    } else {
                        released(app);
                    }
                })
                .build(),
        )
        .manage(State {
            recording: Mutex::new(None),
            client: transcribe::client(),
            options: Mutex::new(Default::default()),
            turn: Default::default(),
            held: Default::default(),
        })
        .plugin(tauri_plugin_autostart::init(Default::default(), None))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            settings::snapshot,
            settings::set_option,
            settings::microphones,
            settings::set_microphone,
            settings::set_shortcut,
            settings::pause_shortcut,
            settings::save,
            settings::retry_recording,
            settings::delete_recording,
            settings::clear_recent,
            settings::copy,
            settings::open_logs
        ])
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
            app.manage(Toggles { polish: polish.clone(), typing: typing.clone(), login: login.clone() });
            let open = MenuItem::with_id(app, "settings", "Settings\u{2026}", true, None::<&str>)?;
            let retry_item = MenuItem::with_id(app, "retry", "Retry last failed recording", true, None::<&str>)?;
            let updates = MenuItem::with_id(app, "update", "Check for updates", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&Menu::with_items(app, &[&open, &retry_item, &polish, &typing, &login, &updates, &quit])?)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "settings" => settings::show(app),
                    "retry" => retry(app),
                    "polish" => set_option(app, "polish", polish.is_checked().unwrap_or(false)),
                    "type" => set_option(app, "type_text", typing.is_checked().unwrap_or(false)),
                    "login" => set_option(app, "login", login.is_checked().unwrap_or(false)),
                    "update" => update::check(app, true),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            update::watch(app.handle());
            // Another program may hold the hotkey; say so instead of quitting.
            overlay::hotkey(readable(&options.hotkey));
            match app.global_shortcut().register(options.hotkey.as_str()) {
                Ok(()) => status(app.handle(), "Ready"),
                Err(_) => status(app.handle(), "Another app is using the hotkey. Close it, then reopen."),
            }
            // Both now, so macOS asks at start and not in the middle of a dictation.
            let (openrouter, groq) = (key("openrouter"), key("groq"));
            if openrouter.is_none() && groq.is_none() {
                settings::show(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start");

    // Closing the settings window must not quit a tray app.
    app.run(|_, event| {
        if let RunEvent::ExitRequested { code: None, api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_read_once_even_when_the_read_is_denied() {
        assert_eq!(key_or("test-denied", || None), None);
        assert_eq!(key_or("test-denied", || panic!("read again")), None);
        assert_eq!(key_or("test-found", || Some("k".into())).as_deref(), Some("k"));
        assert_eq!(key_or("test-found", || panic!("read again")).as_deref(), Some("k"));
    }
}
