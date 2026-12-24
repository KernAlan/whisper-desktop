//! API keys: read once per run, then kept in memory.

use crate::store;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tauri::AppHandle;

const SERVICE: &str = "whisper-desktop";

/// Found or not, so a denied read is not tried again every time Settings refreshes.
static KEYS: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());

/// Environment first (for testing), then what was saved in Settings.
pub fn get(app: &AppHandle, name: &str) -> Option<String> {
    once(name, || {
        std::env::var(format!("{}_API_KEY", name.to_uppercase()))
            .ok()
            .or_else(|| load(app, name))
            .filter(|value| !value.is_empty())
    })
}

fn once(name: &str, read: impl FnOnce() -> Option<String>) -> Option<String> {
    KEYS.lock().unwrap().entry(name.to_string()).or_insert_with(read).clone()
}

pub fn save(app: &AppHandle, openrouter: String, groq: String) -> Result<(), String> {
    for (name, value) in [("openrouter", openrouter), ("groq", groq)] {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        keep(app, name, value)?;
        KEYS.lock().unwrap().insert(name.to_string(), Some(value.to_string()));
    }
    Ok(())
}

fn credential_store(name: &str) -> Option<String> {
    keyring::Entry::new(SERVICE, name).ok()?.get_password().ok()
}

#[cfg(not(target_os = "macos"))]
fn load(_: &AppHandle, name: &str) -> Option<String> {
    credential_store(name)
}

#[cfg(not(target_os = "macos"))]
fn keep(_: &AppHandle, name: &str, value: &str) -> Result<(), String> {
    keyring::Entry::new(SERVICE, name)
        .and_then(|entry| entry.set_password(value))
        .map_err(|e| e.to_string())
}

/// The keychain asks for a password after every update, because the app has no Apple
/// certificate. A file that only this user can read does not.
#[cfg(target_os = "macos")]
fn load(app: &AppHandle, name: &str) -> Option<String> {
    let path = store::dir(app).join("keys.json");
    file::read(&path).remove(name).or_else(|| {
        // Versions up to 2.0.6 used the keychain. Move the key once.
        let value = credential_store(name)?;
        if let Err(error) = file::write(&path, name, &value) {
            crate::log::log!("keys.json: {error}");
        }
        Some(value)
    })
}

#[cfg(target_os = "macos")]
fn keep(app: &AppHandle, name: &str, value: &str) -> Result<(), String> {
    file::write(&store::dir(app).join("keys.json"), name, value).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
mod file {
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    pub fn read(path: &Path) -> BTreeMap<String, String> {
        std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    pub fn write(path: &Path, name: &str, value: &str) -> std::io::Result<()> {
        let mut keys = read(path);
        keys.insert(name.to_string(), value.to_string());
        // A new file each time: the mode only applies when the file is created.
        let new = path.with_extension("new");
        let _ = std::fs::remove_file(&new);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?
            .write_all(&serde_json::to_vec(&keys)?)?;
        std::fs::rename(&new, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_read_once_even_when_the_read_is_denied() {
        assert_eq!(once("test-denied", || None), None);
        assert_eq!(once("test-denied", || panic!("read again")), None);
        assert_eq!(once("test-found", || Some("k".into())).as_deref(), Some("k"));
        assert_eq!(once("test-found", || panic!("read again")).as_deref(), Some("k"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_key_file_keeps_every_key_and_only_its_owner_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("whisper-keys-{}.json", std::process::id()));
        file::write(&path, "openrouter", "a").unwrap();
        // Even if something opened it up in between.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        file::write(&path, "groq", "b").unwrap();
        let keys = file::read(&path);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        std::fs::remove_file(&path).unwrap();
        assert_eq!((keys["openrouter"].as_str(), keys["groq"].as_str(), mode), ("a", "b", 0o600));
    }
}
