# Product Direction

Whisper Desktop is a universal voice keyboard, not a general-purpose agent.

## Core Promise

Speak naturally into any interface, get clean text in the right place, and keep working without touching the keyboard.

The product should make voice a dependable replacement for keyboard input across coding agents, terminals, editors, browsers, chat applications, and other text interfaces. It is a bridge into tools such as Codex, Claude Code, and other agents; it should not attempt to replace those tools or duplicate their reasoning and execution capabilities.

## Product Priorities

1. Insert text into the intended field reliably without stealing or losing focus.
2. Preserve the user's meaning while producing clean, appropriately formatted text.
3. Minimize the need to use a keyboard or mouse for activation, correction, editing, and submission.
4. Keep stop-to-insert latency low and make failures recoverable without losing speech.
5. Adapt narrowly to the active interface when useful, such as prose, Markdown, terminal, or coding-agent prompts.
6. Make installation, permissions, microphone setup, and everyday operation painless.

## Interaction Scope

The product may support:

- Universal voice dictation.
- Spoken corrections and editing commands.
- Basic interface commands such as submit, cancel, undo, and new line.
- Developer vocabulary, file paths, symbols, and application-aware formatting.

The product should not grow into:

- A replacement for coding agents or assistants.
- A general autonomous computer-use agent.
- A system that reads or reasons over the entire screen when focused input context is sufficient.

When choosing between features, prefer the option that makes speaking into existing tools faster, more reliable, and less dependent on keyboard or mouse input.

## Runtime Model

Whisper Desktop is a Tauri 2 application in Rust for Windows and macOS. It lives in the tray, with a small status window and a separate settings window.

1. A global shortcut starts and stops the recording. It can be tapped or held. `Esc` cancels.
2. The status window shows the state and never takes focus.
3. The microphone is recorded to 16 kHz mono WAV.
4. The recording is saved to disk before transcription, and removed once it is delivered.
5. OpenRouter (MAI-Transcribe) transcribes it, with Groq Whisper as the fallback. Optional clean-up is off by default.
6. The text is inserted into the focused window, and the previous clipboard is restored.

The Electron version 1 is retired. Its source is at the tag `v1.2.2`.

## Codebase Index

All paths are in `tauri/`.

- `src-tauri/src/main.rs`: startup, shortcuts, tray, and the record, transcribe and insert flow.
- `src-tauri/src/audio.rs`: microphone capture, silence check, resampling, and splitting of long recordings.
- `src-tauri/src/transcribe.rs`: OpenRouter and Groq requests, and the fallback.
- `src-tauri/src/polish.rs`: optional punctuation clean-up, and the guard that keeps the user's words.
- `src-tauri/src/overlay.rs`: the status window, drawn natively.
- `src-tauri/src/settings.rs` and `ui/index.html`: the settings window.
- `src-tauri/src/store.rs`: options, word list, history, and undelivered recordings.
- `src-tauri/src/keys.rs`: API key storage.
- `src-tauri/src/log.rs`: timings and errors, kept for two weeks.
- `src-tauri/src/update.rs`: self-update from the GitHub release.
- `src-tauri/tauri.conf.json`: version, bundle and updater settings.
- `../.github/workflows/tauri-release.yml`: builds and publishes a version for each `tauri-v*` tag.

## Engineering Invariants

- Do not steal focus from the application receiving dictated text.
- Never discard captured audio on a failed transcription path.
- Preserve the user's content words. If clean-up changes them, insert the raw transcript.
- Restore the previous clipboard after insertion.
- Never write dictated text or API keys to the log.
- Treat transcripts, clipboard contents and recordings as private local user data.
- Keep the bundle identifier, the updater key and the Mac signing certificate. A change breaks updates or resets macOS permissions.
- Add focused tests for changed failure paths and shared behavior.

## Development Commands

```
cd tauri && cargo tauri dev        # run the app
cd tauri/src-tauri && cargo test   # run the tests
```

Before finishing a change, run `cargo test`. For focus, paste, shortcut, microphone or window changes, also try the real app in at least one target application. Publishing steps are in `tauri/README.md`.
