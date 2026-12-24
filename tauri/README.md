# Whisper Desktop 2 (Tauri)

One job: get your voice into the computer, as text, wherever the cursor is.

- `Ctrl+Shift+Space` (`Cmd+Shift+Space` on a Mac) starts and stops. `Esc` cancels.
- The transcript is pasted as it arrives; optional clean-up is off by default. Your clipboard is restored.
- MAI-Transcribe through OpenRouter, with Groq Whisper as fallback.
- Your word list (in Settings) is sent to the transcriber.
- A recording that fails to deliver is kept (last 10). Settings lists them; transcribe one to the clipboard, or delete it.
- Settings (from the tray): failed recordings, your last 20 dictations (kept on this computer, can be turned off), options, API keys and words.
- Tap the shortcut to start and stop, or hold it while you talk. Settings changes the shortcut and the microphone.
- It says so if it hears nothing, and delivers what it has if the mic drops or a recording reaches 20 minutes.

Left out on purpose: live preview, voice editing of selected text, wake phrase,
profiles, history, the CLI, and most settings.

## Install

Get the installer from the `whisper-desktop-2` pre-release on GitHub. The app then
updates itself.

- Windows: run the `-setup.exe`.
- Mac: open the `.dmg`. It is not notarized, so after copying it to Applications run
  `xattr -dr com.apple.quarantine "/Applications/Whisper Desktop.app"`.
  Allow Microphone and Accessibility when asked.

To publish a version: raise `version` in `tauri.conf.json`, commit, and push a tag
`tauri-v<version>`.
