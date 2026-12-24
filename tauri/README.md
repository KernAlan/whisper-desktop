# Whisper Desktop Lite (Tauri trial)

One job: get your voice into the computer, as text, wherever the cursor is.

- `Alt+Shift+Space` (`Option+Shift+Space` on a Mac) starts and stops. `Esc` cancels.
- Text is punctuated without changing your words, then pasted. Your clipboard is restored.
- MAI-Transcribe through OpenRouter, with Groq Whisper as fallback.
- `dictionary.json` from the Electron app is used for spellings during clean-up.
- A recording that fails to deliver is kept (last 10). Use **Retry** in the tray.
- Tray: clean-up on/off, type instead of paste, start at login, API keys, quit.

Left out on purpose: live preview, voice editing of selected text, wake phrase,
profiles, history, the CLI, and most settings.

## Install

- Windows: `cargo build --release` in `src-tauri/`.
- Mac: download the `whisper-lite-mac` artifact from the "Tauri Mac build" workflow.
  The build is not notarized, so after copying it to Applications run
  `xattr -dr com.apple.quarantine "/Applications/Whisper Desktop Lite.app"`.
  Allow Microphone and Accessibility when asked.
