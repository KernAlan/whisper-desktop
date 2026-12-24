//! Self-update from the project's GitHub release channel.

use crate::log::log;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::UpdaterExt;

const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Checks at start and then a few times a day.
pub fn watch(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(10));
        check(&app, false);
        std::thread::sleep(EVERY);
    });
}

/// Installs a newer version if there is one. `asked` reports "nothing new" too.
pub fn check(app: &AppHandle, asked: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let found = match app.updater() {
            Ok(updater) => updater.check().await,
            Err(error) => Err(error),
        };
        match found {
            Ok(Some(update)) => {
                log!("updating to {}", update.version);
                let bytes = match update.download(|_, _| {}, || {}).await {
                    Ok(bytes) => bytes,
                    Err(error) => return log!("update download: {error}"),
                };
                // Never restart in the middle of a dictation.
                while app.state::<crate::State>().recording.lock().unwrap().is_some()
                    || app.get_webview_window("overlay").is_some()
                {
                    std::thread::sleep(Duration::from_secs(5));
                }
                match update.install(bytes) {
                    Ok(()) => app.restart(),
                    Err(error) => log!("update install: {error}"),
                }
            }
            Ok(None) if asked => crate::status(&app, "Up to date"),
            Ok(None) => {}
            Err(error) => {
                log!("update check: {error}");
                if asked {
                    crate::status(&app, "Could not check for updates");
                }
            }
        }
    });
}
