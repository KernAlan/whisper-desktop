# Whisper Desktop Lite (Tauri trial)

Alt+Shift+Space (Option+Shift+Space on a Mac) starts and stops dictation. The text
is pasted into the focused app. No preview, polish, wake word or history yet.

- Windows: `cargo build --release` in `src-tauri/`.
- Mac: download the `whisper-lite-mac` artifact from the "Tauri Mac build" workflow.
  The build is not notarized, so after copying it to Applications run
  `xattr -dr com.apple.quarantine "/Applications/Whisper Desktop Lite.app"`.
  Allow Microphone and Accessibility when asked.
