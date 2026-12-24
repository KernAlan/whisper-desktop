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
- Mac: follow the steps below.

### Mac: first install

1. Open the `.dmg` and copy Whisper Desktop to Applications.
2. The app is not notarized. In Terminal, run
   `xattr -dr com.apple.quarantine "/Applications/Whisper Desktop.app"`.
3. Open the app. If Settings does not open, open it from the tray.
4. Paste your API keys in Settings and save.
5. Press the shortcut and speak. Click **Allow** when macOS asks for the microphone.
   The first recording can be empty; try again.
6. In System Settings > Privacy & Security > Accessibility, turn on Whisper Desktop.
   Without it, the app cannot put text at the cursor.

### Mac: updates

Every version from 2.0.7 is signed with the same certificate, so macOS keeps the
permissions. Only the update from an older version to 2.0.7 or later asks again:

1. **Keys.** Type your Mac login password and click **Always Allow** at every prompt.
   The app then copies the keys out of the keychain and does not ask again.
2. **Microphone.** Click **Allow** when you first use the shortcut.
3. **Accessibility.** The old entry can look on but not work. Clear it, then turn the app on again:
   `tccutil reset Accessibility com.kernalan.whisperdesktop`

The keys are in `~/Library/Application Support/com.kernalan.whisperdesktop/keys.json`.
Only your Mac user can read the file, but it is not encrypted: any program that you run
can read it. Set a spending limit on each key.

### Mac: if something is wrong

| You see | Do this |
|---|---|
| "I heard nothing. Check your mic." | Check the Microphone permission. Versions 2.0.3 to 2.0.5 always record silence on a Mac; install 2.0.7 or later. |
| "the application does not have the permission to simulate input" | Do step 3 above. |
| Password prompts that do not stop | Versions before 2.0.5 do this. Run `pkill -x whisper-desktop`, then install a newer version. |

Settings has a button that opens the logs.

## Publish

To publish a version: raise `version` in `tauri.conf.json`, `Cargo.toml` and
`Cargo.lock`, commit, and push a tag
`tauri-v<version>`.

The Mac build is signed with our own certificate, from the secrets `MAC_CERTIFICATE`
(a base64 `.p12`) and `MAC_CERTIFICATE_PASSWORD`. Keep it: with a new certificate, every
Mac user must give the permissions again.
