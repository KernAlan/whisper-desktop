# Whisper Desktop

Voice typing for Windows and macOS. Press a shortcut, talk, and the text goes where your cursor is.

The app is written in Rust with [Tauri](https://tauri.app). What it does, the Mac setup steps, repairs and publishing are in [tauri/README.md](tauri/README.md).

## Install

1. Get the newest installer from the [Whisper Desktop 2 release](https://github.com/KernAlan/whisper-desktop/releases/tag/whisper-desktop-2): `-setup.exe` for Windows, `_universal.dmg` for macOS. On a Mac, follow the [first install steps](tauri/README.md#mac-first-install).
2. Open Settings from the tray and enter your own API key: [OpenRouter](https://openrouter.ai/keys), [Groq](https://console.groq.com/keys), or both.
3. Put your cursor in a text field, press `Ctrl+Shift+Space` (`Cmd+Shift+Space` on a Mac), and talk. Press it again to stop.

The app updates itself.

## Development

You need [Rust](https://rustup.rs) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```
cargo install tauri-cli --version "^2" --locked
cd tauri
cargo tauri dev
```

Run the tests in `tauri/src-tauri` with `cargo test`.

## Version 1

Version 1 was an Electron app and is no longer developed. Its last version, [v1.2.2](https://github.com/KernAlan/whisper-desktop/releases/tag/v1.2.2), stays available, and its source is at that tag. It has features that version 2 leaves out, such as the wake phrase, voice editing of selected text, the CLI and Linux support.

## License

Apache License 2.0. See the LICENSE file.
