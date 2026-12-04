import {
  chooseBestAudioInputDevice,
  listAudioDevices,
  setPreferredDeviceId,
} from "./core/device-manager.js";
import { AudioEngine } from "./core/audio-engine.js";
import { RecorderController, STATES } from "./core/recorder-controller.js";
import { WakeController } from "./core/wake-controller.js";
import {
  formatError,
  microphoneStatusForError,
  serializeError,
  userMessageForFailure,
} from "./core/error-utils.js";

const MIN_RECORDING_DURATION_MS = 100;
const DEVICE_CHANGE_DEBOUNCE_MS = 450;
const BUSY_RECORDER_STATES = new Set([
  STATES.ARMING,
  STATES.RECORDING,
  STATES.TRANSCRIBING,
  STATES.PASTING,
]);
let controller;
let wakeController;
let runtimeConfig = null;
let wakeRuntimeStatus = { enabled: false, armed: false };
let deviceChangeTimer = null;
let pendingDeviceRefresh = false;
const pendingTargetContexts = new Map();

function updateStatus(message, color) {
  const statusElement = document.getElementById("status");
  if (!statusElement) return;
  statusElement.textContent = message;
  const colors = {
    red: "var(--recording)",
    blue: "var(--working)",
    green: "var(--done)",
    black: "var(--ink)",
  };
  statusElement.style.color = colors[color] || color;
}

function sendDiagnostics(payload) {
  window.electronAPI?.sendDiagnostics?.(payload);
}

const WAVE_SILENCE_FLOOR = 0.02;
const WAVE_GAIN = 2.5;
const WAVE_MIN_SCALE = 0.06;
let waveFrame = null;
let waveTimeDomainData = null;

function renderWaveformFrame() {
  const bars = document.querySelectorAll(".wave span");
  const analyser = controller?.audioEngine?.getAnalyser?.();
  if (analyser && bars.length) {
    if (!waveTimeDomainData || waveTimeDomainData.length !== analyser.fftSize) {
      waveTimeDomainData = new Uint8Array(analyser.fftSize);
    }
    analyser.getByteTimeDomainData(waveTimeDomainData);
    const sliceSize = Math.floor(waveTimeDomainData.length / bars.length);
    bars.forEach((bar, index) => {
      let peak = 0;
      const start = index * sliceSize;
      for (let i = start; i < start + sliceSize; i += 1) {
        const amplitude = Math.abs(waveTimeDomainData[i] - 128) / 128;
        if (amplitude > peak) peak = amplitude;
      }
      if (peak < WAVE_SILENCE_FLOOR) peak = 0;
      const scale = Math.max(WAVE_MIN_SCALE, Math.min(1, peak * WAVE_GAIN));
      bar.style.transform = `scaleY(${scale.toFixed(3)})`;
    });
  }
  waveFrame = requestAnimationFrame(renderWaveformFrame);
}

function startWaveform() {
  if (waveFrame) return;
  waveFrame = requestAnimationFrame(renderWaveformFrame);
}

function stopWaveform() {
  if (waveFrame) {
    cancelAnimationFrame(waveFrame);
    waveFrame = null;
  }
  document.querySelectorAll(".wave span").forEach((bar) => {
    bar.style.transform = "";
  });
}

function platformShortcutDisplay(shortcut) {
  if (!shortcut) return "";
  if (navigator.platform.toLowerCase().includes("mac")) {
    return shortcut
      .replace("CommandOrControl", "\u2318")
      .replace("Shift", "\u21e7")
      .replace("Space", "Space")
      .replace(/\+/g, " + ");
  }
  return shortcut.replace("CommandOrControl", "Ctrl");
}

function renderRuntimeConfig(config) {
  runtimeConfig = config;
  const runtimeInfo = document.getElementById("runtimeInfo");
  const hotkeyHint = document.getElementById("hotkeyHint");
  const commandShortcutOff = !config.commandShortcut || String(config.commandShortcut).toLowerCase() === "off";
  const dictationShortcut = config.shortcutOk === false
    ? "Dictation shortcut unavailable"
    : `${platformShortcutDisplay(config.registeredShortcut || config.shortcut)} dictates`;
  const commandShortcut = commandShortcutOff
    ? ""
    : config.commandShortcutOk === false
    ? "Command shortcut unavailable"
    : `${platformShortcutDisplay(config.registeredCommandShortcut || config.commandShortcut)} edits selection`;
  const wakeLabel = !config.wakePhraseEnabled
    ? "off"
    : wakeRuntimeStatus.error
      ? "unavailable"
      : wakeRuntimeStatus.armed
        ? "listening"
        : "starting";
  if (runtimeInfo) {
    runtimeInfo.textContent = `ASR: ${config.model} | Text: ${config.textModel} | Dictation: ${config.dictationMode} | Dictionary: ${(config.dictionaryTerms || []).length} | Wake: ${wakeLabel}`;
  }
  if (hotkeyHint) {
    hotkeyHint.textContent = commandShortcut
      ? `${dictationShortcut} | ${commandShortcut}`
      : dictationShortcut;
  }
}

function applyRuntimeConfig(config) {
  renderRuntimeConfig(config);
  if (controller) {
    controller.setPreviewIntervalMs(config.previewIntervalMs);
    controller.setDoneHideWindowMs(config.doneHideWindowMs);
    controller.setDictationMode(config.dictationMode);
    controller.setMicIdleReleaseMs(config.micIdleReleaseMs);
  }
  if (wakeController && typeof config.wakePhraseEnabled === "boolean") {
    wakeController.setEnabled(config.wakePhraseEnabled).catch((error) => {
      console.error(`Wake phrase setting failed: ${formatError(error)}`);
    });
  }
}

function renderMode(mode) {
  const chip = document.getElementById("modeChip");
  if (!chip) return;
  chip.textContent = mode === "command" ? "Command" : "Dictation";
}

function truncateMiddle(text, maxLength) {
  if (!text || text.length <= maxLength) return text || "";
  return `${text.slice(0, Math.floor(maxLength / 2))} ... ${text.slice(-Math.floor(maxLength / 2))}`;
}

function updatePreview(text, { mode = "dictation", phase = "preview", selectedText = "", selection, previewParts = 0 } = {}) {
  renderMode(mode);
  document.body.dataset.phase = phase || "idle";
  if (phase === "recording" || phase === "preview") {
    startWaveform();
  } else {
    stopWaveform();
  }
  const previewMeta = document.getElementById("previewMeta");
  const previewText = document.getElementById("previewText");
  const selectedElement = document.getElementById("selectedText");

  if (selectedElement) {
    const shouldShowSelection = mode === "command" && selectedText;
    selectedElement.style.display = shouldShowSelection ? "block" : "none";
    if (shouldShowSelection) {
      selectedElement.textContent = `Selection captured (${selectedText.length} chars): ${truncateMiddle(selectedText, 160)}`;
    } else if (mode === "command") {
      selectedElement.style.display = "block";
      selectedElement.textContent = selection?.ok === false
        ? `No selection captured: ${selection.error || "copy failed"}`
        : "No selection captured. Command will generate new text.";
    } else {
      selectedElement.textContent = "";
    }
  }

  if (previewMeta) {
    const labels = {
      recording: mode === "command" ? "Listening for command" : "Listening",
      preview: mode === "command"
        ? "Command preview"
        : previewParts > 1
          ? `Live preview (${previewParts} parts)`
          : "Live preview",
      final: mode === "command" ? "Command heard" : "Final transcript",
      polished: "Polished transcript",
      result: "Rewrite result",
      recovering: "Recovering",
      recovery: "Recovery",
      error: "Needs retry",
    };
    previewMeta.textContent = labels[phase] || "Preview";
  }

  if (previewText) {
    if (text && text.trim()) {
      previewText.textContent = text.trim();
    } else if (phase === "recording") {
      previewText.textContent = "Listening...";
    } else {
      previewText.textContent = "Waiting for speech.";
    }
  }
}

function updateRecoveryActions(payload = null) {
  const root = document.getElementById("recoveryActions");
  const copyPartial = document.getElementById("copyPartial");
  const copyCommand = document.getElementById("copyRecoveryCommand");
  const retryRecovery = document.getElementById("retryRecovery");
  const retryMic = document.getElementById("retryMic");
  const testMic = document.getElementById("testMic");
  const pastePartial = document.getElementById("pastePartial");
  const retryPaste = document.getElementById("retryPaste");
  const undoLastInsert = document.getElementById("undoLastInsert");
  const copyOutput = document.getElementById("copyOutput");
  const showHistory = document.getElementById("showHistory");
  const openSettings = document.getElementById("openSettings");
  const dismissWindow = document.getElementById("dismissWindow");
  if (!root || !copyPartial || !copyCommand || !retryRecovery) return;

  const shouldShow = Boolean(payload?.show);
  const processing = Boolean(payload?.processing);
  root.style.display = shouldShow ? "flex" : "none";
  retryRecovery.style.display = !processing && (payload?.savedAudio || payload?.target) ? "inline-block" : "none";
  copyPartial.style.display = !processing && (payload?.copyPartial || payload?.partialText) ? "inline-block" : "none";
  if (pastePartial) pastePartial.style.display = !processing && (payload?.pastePartial || payload?.partialText) ? "inline-block" : "none";
  copyCommand.style.display = !processing && (payload?.copyCommand || payload?.command) ? "inline-block" : "none";
  if (retryMic) retryMic.style.display = !processing && payload?.retryMic ? "inline-block" : "none";
  if (testMic) testMic.style.display = !processing && payload?.testMic ? "inline-block" : "none";
  if (retryPaste) retryPaste.style.display = !processing && payload?.retryPaste ? "inline-block" : "none";
  if (undoLastInsert) undoLastInsert.style.display = !processing && payload?.undo ? "inline-block" : "none";
  if (copyOutput) copyOutput.style.display = !processing && payload?.copyOutput ? "inline-block" : "none";
  if (showHistory) showHistory.style.display = !processing && payload?.history !== false ? "inline-block" : "none";
  if (openSettings) openSettings.style.display = !processing && payload?.settings ? "inline-block" : "none";
  if (dismissWindow) {
    dismissWindow.style.display = payload?.dismiss === false ? "none" : "inline-block";
    dismissWindow.textContent = payload?.cancel ? "Cancel" : "Close";
  }
}

function hideHistoryPanel() {
  const panel = document.getElementById("historyPanel");
  if (!panel) return;
  panel.style.display = "none";
  panel.replaceChildren();
}

async function renderHistoryPanel() {
  const panel = document.getElementById("historyPanel");
  if (!panel) return;
  const entries = await controller.loadTranscriptHistory(5);
  panel.replaceChildren();
  panel.style.display = "block";
  if (!entries.length) {
    const empty = document.createElement("div");
    empty.className = "historyText";
    empty.textContent = "No saved transcripts yet.";
    panel.appendChild(empty);
    return;
  }

  for (const entry of entries) {
    const row = document.createElement("div");
    row.className = "historyItem";

    const text = document.createElement("div");
    text.className = "historyText";
    const meta = document.createElement("span");
    meta.className = "historyMeta";
    const date = entry.modified ? new Date(entry.modified).toLocaleTimeString() : "";
    meta.textContent = `${date} | ${entry.chars || String(entry.text || "").length} chars`;
    text.textContent = String(entry.text || "").replace(/\s+/g, " ").slice(0, 120);
    text.appendChild(meta);

    const paste = document.createElement("button");
    paste.type = "button";
    paste.textContent = "Paste";
    paste.addEventListener("click", () => {
      controller.setRecoveryText(entry.text);
      controller.pasteRecoveryPartial();
    });

    const copy = document.createElement("button");
    copy.type = "button";
    copy.textContent = "Copy";
    copy.addEventListener("click", async () => {
      controller.setRecoveryText(entry.text);
      await controller.copyRecoveryPartial();
    });

    row.append(text, paste, copy);
    panel.appendChild(row);
  }
}

async function refreshMicSelection({ requestAccess = true, silentIfUnchanged = false } = {}) {
  if (!controller) return { ok: false, error: "not initialized" };
  try {
    if (requestAccess) {
      await controller.requestMicrophoneAccess();
    }
    const previousDevice = controller.audioEngine.getActiveDevice();
    const device = await controller.audioEngine.refreshDeviceSelection();
    if (!device) {
      await controller.audioEngine.releaseStream?.();
      updateStatus("No microphone found", "red");
      return { ok: false, error: "No microphone found" };
    }
    const changed =
      device.id !== previousDevice.id || device.label !== previousDevice.label;
    if (
      changed &&
      controller.audioEngine.hasLiveStream?.() &&
      !BUSY_RECORDER_STATES.has(controller.getState())
    ) {
      await controller.audioEngine.releaseStream();
    }
    if (silentIfUnchanged && !changed) {
      if (
        wakeController?.enabled &&
        !wakeController.armed &&
        !BUSY_RECORDER_STATES.has(controller.getState())
      ) {
        const wakeStatus = await wakeController.rearm();
        if (wakeStatus?.error) {
          sendDiagnostics({ type: "wake-status", status: "error", error: wakeStatus.error });
        }
      }
      return { ok: true, label: device.label, deviceId: device.id, unchanged: true };
    }
    if (!BUSY_RECORDER_STATES.has(controller.getState())) {
      updateStatus(`Mic selected (${device.label})`, "black");
      updateRecoveryActions(null);
    }
    sendDiagnostics({
      type: "mic-refresh",
      status: "ok",
      label: device.label,
      deviceId: device.id,
    });
    if (
      wakeController?.enabled &&
      !BUSY_RECORDER_STATES.has(controller.getState())
    ) {
      const wakeStatus = await wakeController.rearm();
      if (wakeStatus?.error) {
        sendDiagnostics({ type: "wake-status", status: "error", error: wakeStatus.error });
      }
    }
    return { ok: true, label: device.label, deviceId: device.id };
  } catch (error) {
    const errorText = formatError(error);
    console.error(`Mic refresh failed: ${errorText}`);
    if (!BUSY_RECORDER_STATES.has(controller.getState())) {
      updateStatus(microphoneStatusForError(error), "red");
      updateRecoveryActions({
        show: true,
        retryMic: true,
        testMic: true,
        settings: true,
      });
    }
    sendDiagnostics({ type: "mic-refresh", status: "error", error: serializeError(error) });
    return { ok: false, error: errorText };
  }
}

async function testMicrophone() {
  let stream = null;
  let audioContext = null;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    audioContext = new (window.AudioContext || window.webkitAudioContext)();
    const analyser = audioContext.createAnalyser();
    const microphone = audioContext.createMediaStreamSource(stream);
    microphone.connect(analyser);
    analyser.fftSize = 256;
    const dataArray = new Uint8Array(analyser.frequencyBinCount);

    let detected = false;
    for (let i = 0; i < 20; i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 100));
      analyser.getByteFrequencyData(dataArray);
      const average = dataArray.reduce((sum, value) => sum + value, 0) / dataArray.length;
      if (average > 10) detected = true;
    }

    if (detected) {
      updateStatus("Microphone is working", "green");
      updateRecoveryActions(null);
      return { detected: true };
    }
    updateStatus("No audio detected", "red");
    updateRecoveryActions({
      show: true,
      retryMic: true,
      testMic: true,
      settings: true,
    });
    return { detected: false };
  } catch (error) {
    const errorText = formatError(error);
    console.error(`Error testing microphone: ${errorText}`);
    updateStatus(microphoneStatusForError(error), "red");
    updateRecoveryActions({
      show: true,
      retryMic: true,
      testMic: true,
      settings: true,
    });
    return { detected: false, error: errorText };
  } finally {
    if (stream) {
      stream.getTracks().forEach((track) => track.stop());
    }
    if (audioContext && audioContext.state !== "closed") {
      await audioContext.close().catch(() => {});
    }
  }
}

async function boot() {
  runtimeConfig = await window.electronAPI.getRuntimeConfig();
  const isMac = navigator.platform.toLowerCase().includes("mac");
  applyRuntimeConfig(runtimeConfig);
  const audioEngine = new AudioEngine({
    chooseDevice: chooseBestAudioInputDevice,
    setPreferredDeviceId,
    onDiagnostics: sendDiagnostics,
  });

  const requestMicrophoneAccess = isMac
    ? () => window.electronAPI.requestMicrophoneAccess()
    : async () => true;

  wakeController = new WakeController({
    audioEngine,
    requestMicrophoneAccess,
    startWakeWord: (options) => window.electronAPI.startWakeWord(options),
    stopWakeWord: () => window.electronAPI.stopWakeWord(),
    sendWakeWordFrame: (frame) => window.electronAPI.sendWakeWordFrame(frame),
    isRecorderBusy: () => {
      const state = controller?.getState?.();
      return Boolean(state && ![STATES.IDLE, STATES.ERROR].includes(state));
    },
    onWakeWord: async (payload = {}) => {
      if (!controller || controller.getState() !== STATES.IDLE) return;
      const targetCaptureId = String(payload.targetCaptureId || "");
      const targetContext = pendingTargetContexts.get(targetCaptureId) || null;
      pendingTargetContexts.delete(targetCaptureId);
      await controller.startRecording({
        mode: "dictation",
        dictationMode: runtimeConfig?.dictationMode,
        wakeActivated: true,
        targetCaptureId,
        targetContext,
      });
    },
    onClosePhrase: async () => {
      if (controller?.getState() === STATES.RECORDING) {
        await controller.stopRecording({ closePhrase: true });
      }
    },
    onStatus: (status) => {
      wakeRuntimeStatus = status;
      if (runtimeConfig) renderRuntimeConfig(runtimeConfig);
      sendDiagnostics({
        type: "wake-status",
        enabled: Boolean(status.enabled),
        armed: Boolean(status.armed),
        waiting: Boolean(status.waiting),
        error: status.error || "",
      });
      if (status.error) {
        updateStatus(`Wake phrase unavailable: ${status.error}`, "red");
      }
    },
  });

  controller = new RecorderController({
    audioEngine,
    minRecordingDurationMs: MIN_RECORDING_DURATION_MS,
    mediaRecorderTimesliceMs: runtimeConfig.recorderTimesliceMs || 150,
    doneHideWindowMs: runtimeConfig.doneHideWindowMs || 900,
    hideWindow: isMac ? () => window.electronAPI.hideWindow() : null,
    dismissWindow: () => window.electronAPI.hideWindow(),
    scheduleHideWindow: (delayMs) => window.electronAPI.scheduleHideWindow(delayMs),
    cancelHideWindow: () => window.electronAPI.cancelHideWindow(),
    focusRestoreDelayMs: isMac ? 180 : 60,
    micIdleReleaseMs: runtimeConfig.micIdleReleaseMs,
    shouldKeepStreamOpen: () => Boolean(wakeController?.enabled),
    requestMicrophoneAccess,
    transcribeAudio: (arrayBuffer) => window.electronAPI.transcribeAudio(arrayBuffer),
    transcribePreview: (arrayBuffer) => window.electronAPI.transcribePreview(arrayBuffer),
    transcribeCheckpoint: (arrayBuffer, options) => window.electronAPI.transcribeCheckpoint(arrayBuffer, options),
    transcribeAudioChunked: (arrayBuffers) => window.electronAPI.transcribeAudioChunked(arrayBuffers),
    retryRecovery: (target, options) => window.electronAPI.retryRecovery(target, options),
    deleteRecovery: (target) => window.electronAPI.deleteRecovery(target),
    listTranscripts: (limit) => window.electronAPI.listTranscripts(limit),
    polishDictation: (payload) => window.electronAPI.polishDictation(payload),
    processCommand: (payload) => window.electronAPI.processCommand(payload),
    simulateTyping: (text, options) => window.electronAPI.simulateTyping(text, options),
    undoLastInsertion: () => window.electronAPI.undoLastInsertion(),
    copyText: (text) => window.electronAPI.copyText(text),
    updateStatus,
    updatePreview,
    updateRecoveryActions,
    onDiagnostics: sendDiagnostics,
    onStateChange: async (state, detail) => {
      await wakeController.handleRecorderState(state, STATES, detail);
      if (pendingDeviceRefresh && !BUSY_RECORDER_STATES.has(state)) {
        pendingDeviceRefresh = false;
        refreshMicSelection({ requestAccess: false, silentIfUnchanged: true }).catch((error) => {
          console.error(`Deferred mic refresh failed: ${formatError(error)}`);
        });
      }
    },
  });
  controller.setPreviewIntervalMs(runtimeConfig.previewIntervalMs);
  controller.setDictationMode(runtimeConfig.dictationMode);
  controller.setMicIdleReleaseMs(runtimeConfig.micIdleReleaseMs);

  window.addEventListener("beforeunload", () => {
    clearTimeout(deviceChangeTimer);
    deviceChangeTimer = null;
    wakeController?.disarm().catch(() => {});
    const release = controller.audioEngine.releaseStream?.();
    if (release && typeof release.catch === "function") {
      release.catch(() => {});
    }
  });

  try {
    await controller.initialize();
    await wakeController.setEnabled(Boolean(runtimeConfig.wakePhraseEnabled));
    if (runtimeConfig.apiKeyOk === false) {
      updateStatus("API key missing", "red");
      updatePreview("Set GROQ_API_KEY before recording.", { phase: "error" });
      updateRecoveryActions({ show: true, settings: true });
      sendDiagnostics({ type: "api-key-missing" });
    }
  } catch (error) {
    const errorText = formatError(error);
    console.error(`Failed to initialize recorder: ${errorText}`);
    sendDiagnostics({ type: "mic-init-error", error: serializeError(error) });
    updateStatus(microphoneStatusForError(error), "red");
    updatePreview(userMessageForFailure(error, "Microphone is not ready."), { phase: "error" });
    updateRecoveryActions({
      show: true,
      retryMic: true,
      testMic: true,
      settings: true,
    });
  }

  const audioDevices = await listAudioDevices().catch(() => []);
  if (audioDevices.length) {
    const compactDevices = audioDevices.map((d) =>
      (d.label || d.deviceId || "unlabeled").slice(0, 40)
    );
    sendDiagnostics({
      type: "audio-devices",
      count: audioDevices.length,
      devices: compactDevices,
    });
  }

  window.electronAPI.onToggleRecording((payload = {}) => {
    if (!payload.showRecovery) {
      updateRecoveryActions(null);
      hideHistoryPanel();
    }
    if (runtimeConfig?.apiKeyOk === false) {
      updateStatus("API key missing", "red");
      updatePreview("Set GROQ_API_KEY before recording.", {
        mode: payload.mode || "dictation",
        phase: "error",
        selectedText: payload.selectedText || "",
        selection: payload.selection,
      });
      updateRecoveryActions({ show: true, settings: true });
      sendDiagnostics({ type: "api-key-missing" });
      window.electronAPI.showWindow?.();
      return;
    }
    controller.toggleRecording(payload).catch((error) => {
      console.error("Toggle failed:", error);
      updateStatus("Toggle failed", "red");
    });
  });

  window.electronAPI.onTargetContextCaptured?.((payload = {}) => {
    const handled = controller.setTargetContext(payload.targetCaptureId, payload.targetContext);
    if (!handled && payload.targetCaptureId) {
      pendingTargetContexts.set(String(payload.targetCaptureId), payload.targetContext || null);
      while (pendingTargetContexts.size > 10) {
        pendingTargetContexts.delete(pendingTargetContexts.keys().next().value);
      }
    }
  });

  window.electronAPI.onWakeWordDetected?.((payload = {}) => {
    wakeController.handleWakeWord(payload).catch((error) => {
      console.error(`Wake activation failed: ${formatError(error)}`);
      updateStatus("Wake activation failed", "red");
    });
  });

  document.getElementById("retryRecovery")?.addEventListener("click", () => {
    controller.retrySavedRecovery().catch((error) => {
      console.error("Manual recovery retry failed:", error);
      updateStatus("Retry failed", "red");
    });
  });

  document.getElementById("copyPartial")?.addEventListener("click", () => {
    controller.copyRecoveryPartial().catch((error) => {
      console.error("Copy partial failed:", error);
      updateStatus("Copy failed", "red");
    });
  });

  document.getElementById("pastePartial")?.addEventListener("click", () => {
    controller.pasteRecoveryPartial().catch((error) => {
      console.error(`Paste draft failed: ${formatError(error)}`);
      updateStatus("Paste failed", "red");
    });
  });

  document.getElementById("copyRecoveryCommand")?.addEventListener("click", () => {
    controller.copyRecoveryCommand().catch((error) => {
      console.error("Copy command failed:", error);
      updateStatus("Copy failed", "red");
    });
  });

  document.getElementById("retryMic")?.addEventListener("click", () => {
    refreshMicSelection();
  });

  document.getElementById("testMic")?.addEventListener("click", () => {
    testMicrophone();
  });

  document.getElementById("openSettings")?.addEventListener("click", () => {
    window.electronAPI.openSettings?.();
  });

  document.getElementById("settingsButton")?.addEventListener("click", () => {
    controller.discardRecording();
    window.electronAPI.openSettings?.();
  });

  document.getElementById("retryPaste")?.addEventListener("click", () => {
    controller.retryLastPaste().catch((error) => {
      console.error(`Retry paste failed: ${formatError(error)}`);
      updateStatus("Retry paste failed", "red");
    });
  });

  document.getElementById("undoLastInsert")?.addEventListener("click", () => {
    controller.undoLastInsertion().catch((error) => {
      console.error(`Undo failed: ${formatError(error)}`);
      updateStatus("Undo failed", "red");
    });
  });

  document.getElementById("copyOutput")?.addEventListener("click", () => {
    controller.copyLastOutput().catch((error) => {
      console.error(`Copy text failed: ${formatError(error)}`);
      updateStatus("Copy failed", "red");
    });
  });

  document.getElementById("showHistory")?.addEventListener("click", () => {
    renderHistoryPanel().catch((error) => {
      console.error(`History failed: ${formatError(error)}`);
      updateStatus("History failed", "red");
    });
  });

  document.getElementById("dismissWindow")?.addEventListener("click", () => {
    hideHistoryPanel();
    controller.dismissWindowNow().catch((error) => {
      console.error(`Close failed: ${formatError(error)}`);
      updateStatus("Close failed", "red");
    });
  });

  document.getElementById("closeWindow")?.addEventListener("click", () => {
    hideHistoryPanel();
    controller.dismissWindowNow().catch((error) => {
      console.error(`Close failed: ${formatError(error)}`);
      updateStatus("Close failed", "red");
    });
  });

  window.electronAPI.onTypingProgress?.((progress = {}) => {
    if (progress.total > 1) {
      updateStatus(`Inserting ${progress.index}/${progress.total}...`, "green");
    }
  });

  window.electronAPI.onRuntimeConfigUpdated?.((nextConfig) => {
    applyRuntimeConfig(nextConfig);
  });

  window.electronAPI.onAppResume?.(() => {
    controller.audioEngine.invalidateDeviceCache?.();
    if (BUSY_RECORDER_STATES.has(controller.getState())) {
      pendingDeviceRefresh = true;
      return;
    }
    refreshMicSelection({ requestAccess: false, silentIfUnchanged: true }).catch((error) => {
      console.error(`Resume refresh failed: ${formatError(error)}`);
    });
  });

  navigator.mediaDevices?.addEventListener?.("devicechange", () => {
    controller.audioEngine.invalidateDeviceCache?.();
    clearTimeout(deviceChangeTimer);
    deviceChangeTimer = setTimeout(() => {
      deviceChangeTimer = null;
      if (BUSY_RECORDER_STATES.has(controller.getState())) {
        pendingDeviceRefresh = true;
        return;
      }
      refreshMicSelection({ requestAccess: false, silentIfUnchanged: true }).catch((error) => {
        console.error(`Device change refresh failed: ${formatError(error)}`);
      });
    }, DEVICE_CHANGE_DEBOUNCE_MS);
  });

  window.electronAPI.onRefreshMic(async () => {
    const result = await refreshMicSelection();
    window.electronAPI.sendRefreshMicResult(result);
  });

  window.electronAPI.onTestMic(async () => {
    const result = await testMicrophone();
    window.electronAPI.sendTestMicResult(result);
  });

  window.electronAPI.onRetryPaste(async (text) => {
    try {
      await window.electronAPI.simulateTyping(text);
    } catch (error) {
      console.error("Retry paste failed:", error);
    }
  });

  window.electronAPI.onListDevices(async () => {
    const devices = await listAudioDevices().catch(() => []);
    window.electronAPI.sendListDevicesResult({
      devices: devices.map((d) => ({
        label: d.label || "unknown",
        deviceId: d.deviceId || "unknown",
      })),
    });
  });
}

boot().catch((error) => {
  console.error("Renderer boot failed:", error);
  updateStatus("Boot failed", "red");
});
