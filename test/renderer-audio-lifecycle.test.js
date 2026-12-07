const test = require("node:test");
const assert = require("node:assert/strict");

function installBrowserAudioStubs({ getUserMedia, AudioContext }) {
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const previousWindow = globalThis.window;

  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      mediaDevices: {
        getUserMedia,
      },
    },
  });
  globalThis.window = { AudioContext };

  return () => {
    if (previousNavigator) {
      Object.defineProperty(globalThis, "navigator", previousNavigator);
    } else {
      delete globalThis.navigator;
    }
    globalThis.window = previousWindow;
  };
}

function createTrack() {
  return {
    readyState: "live",
    stopped: false,
    stop() {
      this.stopped = true;
      this.readyState = "ended";
    },
  };
}

function createStream(track, label = "Desk Mic") {
  return {
    getTracks() {
      return [track];
    },
    getAudioTracks() {
      return [{ label }];
    },
  };
}

function createAudioContextClass({ failSource = false, closedContexts = [], initialState = "running", resumedContexts = [] } = {}) {
  return class FakeAudioContext {
    constructor() {
      this.state = initialState;
      closedContexts.push(this);
    }

    createAnalyser() {
      return {};
    }

    createMediaStreamSource() {
      if (failSource) throw new Error("source setup failed");
      return { connect() {} };
    }

    async resume() {
      resumedContexts.push(this);
      this.state = "running";
    }

    async close() {
      this.state = "closed";
    }
  };
}

async function waitFor(assertion, timeoutMs = 1000) {
  const startedAt = Date.now();
  let lastError;
  while (Date.now() - startedAt < timeoutMs) {
    try {
      assertion();
      return;
    } catch (error) {
      lastError = error;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
  }
  throw lastError || new Error("Timed out");
}

function createControllerDeps(overrides = {}) {
  const noop = () => {};
  return {
    minRecordingDurationMs: 0,
    mediaRecorderTimesliceMs: 150,
    doneHideWindowMs: 1,
    hideWindow: null,
    dismissWindow: async () => {},
    scheduleHideWindow: async () => {},
    cancelHideWindow: async () => {},
    requestMicrophoneAccess: async () => true,
    transcribeAudio: async () => "hello world",
    transcribeAudioChunked: null,
    transcribePreview: null,
    transcribeCheckpoint: null,
    retryRecovery: null,
    deleteRecovery: null,
    listTranscripts: null,
    polishDictation: null,
    processCommand: null,
    simulateTyping: async () => ({ ok: true }),
    copyText: null,
    updateStatus: noop,
    updatePreview: noop,
    updateRecoveryActions: noop,
    onDiagnostics: noop,
    ...overrides,
  };
}

test("AudioEngine selection does not open capture and releaseStream stops capture", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const track = createTrack();
  const closedContexts = [];
  let getUserMediaCalls = 0;
  const restore = installBrowserAudioStubs({
    getUserMedia: async () => {
      getUserMediaCalls += 1;
      return createStream(track);
    },
    AudioContext: createAudioContextClass({ closedContexts }),
  });

  try {
    const preferred = [];
    const engine = new AudioEngine({
      chooseDevice: async () => ({ deviceId: "desk-mic", label: "Desk Mic" }),
      setPreferredDeviceId: (id) => preferred.push(id),
      onDiagnostics: () => {},
    });

    const selected = await engine.refreshDeviceSelection();
    assert.deepEqual(selected, { id: "desk-mic", label: "Desk Mic" });
    assert.equal(getUserMediaCalls, 0);

    await engine.ensureStream();
    assert.equal(getUserMediaCalls, 1);
    assert.equal(track.stopped, false);

    await engine.releaseStream();
    assert.equal(track.stopped, true);
    assert.equal(engine.activeStream, null);
    assert.equal(engine.getAnalyser(), null);
    assert.equal(closedContexts[0].state, "closed");
    assert.deepEqual(preferred, ["desk-mic", "desk-mic"]);
  } finally {
    restore();
  }
});

test("AudioEngine releases capture if WebAudio setup fails after getUserMedia", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const track = createTrack();
  const restore = installBrowserAudioStubs({
    getUserMedia: async () => createStream(track),
    AudioContext: createAudioContextClass({ failSource: true }),
  });

  try {
    const engine = new AudioEngine({
      chooseDevice: async () => ({ deviceId: "desk-mic", label: "Desk Mic" }),
      setPreferredDeviceId: () => {},
      onDiagnostics: () => {},
    });

    await assert.rejects(engine.ensureStream(), /source setup failed/);
    assert.equal(track.stopped, true);
    assert.equal(engine.activeStream, null);
  } finally {
    restore();
  }
});

test("AudioEngine resumes a suspended context for local PCM processing", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const resumedContexts = [];
  const restore = installBrowserAudioStubs({
    getUserMedia: async () => createStream(createTrack()),
    AudioContext: createAudioContextClass({ initialState: "suspended", resumedContexts }),
  });

  try {
    const engine = new AudioEngine({
      chooseDevice: async () => ({ deviceId: "desk-mic", label: "Desk Mic" }),
      setPreferredDeviceId: () => {},
      onDiagnostics: () => {},
    });

    await engine.ensureStream();
    assert.equal(resumedContexts.length, 1);
    assert.equal(engine.audioContext.state, "running");
  } finally {
    restore();
  }
});

test("RecorderController initialize selects device without requesting or opening mic", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  let requestAccessCalls = 0;
  let ensureStreamCalls = 0;
  let refreshSelectionCalls = 0;

  const controller = new RecorderController(createControllerDeps({
    audioEngine: {
      async refreshDeviceSelection() {
        refreshSelectionCalls += 1;
        return { id: "desk-mic", label: "Desk Mic" };
      },
      async ensureStream() {
        ensureStreamCalls += 1;
        throw new Error("should not open stream during initialize");
      },
      getActiveDevice() {
        return { id: "desk-mic", label: "Desk Mic" };
      },
      async releaseStream() {},
    },
    requestMicrophoneAccess: async () => {
      requestAccessCalls += 1;
      return true;
    },
  }));

  await controller.initialize();

  assert.equal(controller.getState(), STATES.IDLE);
  assert.equal(refreshSelectionCalls, 1);
  assert.equal(requestAccessCalls, 0);
  assert.equal(ensureStreamCalls, 0);
});

test("RecorderController waits for the matching asynchronous target context", async () => {
  const { RecorderController } = await import("../src/renderer/core/recorder-controller.js");
  const controller = new RecorderController(createControllerDeps());
  controller.targetCaptureId = "capture-1";
  controller.targetContextPending = true;

  const waiting = controller._waitForTargetContext(100);
  assert.equal(controller.setTargetContext("stale-capture", { available: true }), false);
  setTimeout(() => {
    controller.setTargetContext("capture-1", {
      available: true,
      platform: "win32",
      windowId: "42",
      appName: "editor",
    });
  }, 10);

  const context = await waiting;
  assert.equal(context.appName, "editor");
  assert.equal(controller.targetContextPending, false);
});

test("RecorderController releases mic when a recording stops", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  const previousMediaRecorder = globalThis.MediaRecorder;
  let releaseCalls = 0;
  let ensureStreamCalls = 0;
  let transcribeCalls = 0;

  class FakeMediaRecorder {
    constructor(stream) {
      this.stream = stream;
      this.state = "inactive";
    }

    start() {
      this.state = "recording";
    }

    requestData() {}

    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([new Uint8Array(1200)]) });
      this.onstop?.();
    }
  }

  globalThis.MediaRecorder = FakeMediaRecorder;

  try {
    const controller = new RecorderController(createControllerDeps({
      audioEngine: {
        async refreshDeviceSelection() {
          return { id: "desk-mic", label: "Desk Mic" };
        },
        async ensureStream() {
          ensureStreamCalls += 1;
          return {};
        },
        getActiveDevice() {
          return { id: "desk-mic", label: "Desk Mic" };
        },
        async releaseStream() {
          releaseCalls += 1;
        },
      },
      transcribeAudio: async () => {
        transcribeCalls += 1;
        assert.equal(releaseCalls, 1);
        return "hello world";
      },
    }));

    await controller.startRecording();
    assert.equal(controller.getState(), STATES.RECORDING);
    assert.equal(ensureStreamCalls, 1);

    assert.equal(controller.stopRecording(), true);
    await waitFor(() => assert.equal(controller.getState(), STATES.IDLE));

    assert.equal(releaseCalls, 1);
    assert.equal(transcribeCalls, 1);
  } finally {
    globalThis.MediaRecorder = previousMediaRecorder;
  }
});

test("RecorderController rotates a quiet long recording and assembles stable checkpoints", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  const previousMediaRecorder = globalThis.MediaRecorder;
  const checkpointIndexes = [];
  const pasted = [];
  let finalTranscribeCalls = 0;

  class FakeMediaRecorder {
    constructor() {
      this.state = "inactive";
    }
    start() {
      this.state = "recording";
    }
    requestData() {}
    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([new Uint8Array(1200)]) });
      this.onstop?.();
    }
  }
  globalThis.MediaRecorder = FakeMediaRecorder;

  try {
    const controller = new RecorderController(createControllerDeps({
      segmentMinMs: 0,
      segmentMaxMs: 100000,
      segmentSilenceMs: 0,
      segmentMonitorMs: 100000,
      audioEngine: {
        async ensureStream() { return {}; },
        getAnalyser() {
          return {
            fftSize: 8,
            getFloatTimeDomainData(values) { values.fill(0); },
          };
        },
        async releaseStream() {},
      },
      transcribeAudio: async () => {
        finalTranscribeCalls += 1;
        return "unexpected";
      },
      transcribeCheckpoint: async (_buffer, options) => {
        checkpointIndexes.push(options.index);
        return {
          ok: true,
          text: options.index === 0 ? "first segment" : "second segment",
          recovery: {
            name: `segment-${options.index}`,
            sessionId: options.sessionId,
            index: options.index,
            total: 0,
            checkpoint: true,
          },
        };
      },
      deleteRecovery: async () => ({ ok: true }),
      simulateTyping: async (text) => {
        pasted.push(text);
        return { ok: true };
      },
    }));

    await controller.startRecording();
    controller._monitorSegment(controller.segmentStartedAt + 1000);
    await waitFor(() => assert.equal(checkpointIndexes.length, 1));
    assert.equal(await controller.toggleRecording({ showRecovery: true }), true);
    await waitFor(() => assert.equal(controller.getState(), STATES.IDLE));

    assert.deepEqual(checkpointIndexes, [0, 1]);
    assert.equal(finalTranscribeCalls, 0);
    assert.deepEqual(pasted, ["first segment second segment"]);
  } finally {
    globalThis.MediaRecorder = previousMediaRecorder;
  }
});

test("RecorderController hands focus back while the polish request is still in flight", async () => {
  const { RecorderController } = await import("../src/renderer/core/recorder-controller.js");
  const order = [];
  let hiddenBeforePolishResolved = false;

  const controller = new RecorderController(createControllerDeps({
    focusRestoreDelayMs: 5,
    hideWindow: async () => {
      order.push("hide");
    },
    polishDictation: async ({ transcript }) => {
      await new Promise((resolve) => setTimeout(resolve, 40));
      hiddenBeforePolishResolved = order.includes("hide");
      order.push("polish");
      return `${transcript}.`;
    },
    simulateTyping: async () => {
      order.push("paste");
      return { ok: true };
    },
  }));

  const result = await controller._processTranscriptForPaste("hello world");

  // The hide must land during the polish call, not after it. Running it
  // afterwards put the full focus handoff on every dictation's critical path.
  assert.equal(hiddenBeforePolishResolved, true);
  assert.deepEqual(order, ["hide", "polish", "paste"]);
  assert.equal(result.outputText, "hello world.");
});

test("RecorderController still hands focus back when no polish runs", async () => {
  const { RecorderController } = await import("../src/renderer/core/recorder-controller.js");
  const order = [];
  const controller = new RecorderController(createControllerDeps({
    focusRestoreDelayMs: 5,
    hideWindow: async () => {
      order.push("hide");
    },
    simulateTyping: async () => {
      order.push("paste");
      return { ok: true };
    },
  }));
  controller.setDictationMode("fast");

  await controller._processTranscriptForPaste("hello world");

  assert.deepEqual(order, ["hide", "paste"]);
});

test("RecorderController drops the close phrase before polishing or pasting", async () => {
  const { RecorderController } = await import("../src/renderer/core/recorder-controller.js");
  const polished = [];
  let pastedText = "";

  const controller = new RecorderController(createControllerDeps({
    focusRestoreDelayMs: 1,
    transcribeAudio: async () => "Take all the items home. Stop whisper.",
    polishDictation: async ({ transcript }) => {
      polished.push(transcript);
      return transcript;
    },
    simulateTyping: async (text) => {
      pastedText = text;
      return { ok: true };
    },
  }));

  await controller.handleRecordingStop([new Blob([new Uint8Array(2000)])]);

  // The phrase must be gone before the polish sees it: asking the model to
  // punctuate "Stop whisper." is how it came back as "Stop, whisper."
  assert.deepEqual(polished, ["Take all the items home."]);
  assert.equal(pastedText, "Take all the items home.");
});

test("RecorderController trims a clipped close phrase only when the detector stopped it", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");

  async function pasteAfterStop({ closePhrase }) {
    let pastedText = "";
    const controller = new RecorderController(createControllerDeps({
      focusRestoreDelayMs: 1,
      minRecordingDurationMs: 0,
      // The detector cut the recording mid-phrase, so this is all that came back.
      transcribeAudio: async () => "Take all the items home. Stop.",
      simulateTyping: async (text) => {
        pastedText = text;
        return { ok: true };
      },
    }));
    controller.setDictationMode("fast");
    controller.stateMachine.transition(STATES.RECORDING, "test");
    controller.recordingStartedAt = Date.now();
    controller.stopRecording(closePhrase ? { closePhrase: true } : undefined);
    await controller.handleRecordingStop([new Blob([new Uint8Array(2000)])]);
    return pastedText;
  }

  assert.equal(await pasteAfterStop({ closePhrase: true }), "Take all the items home.");
  // The hotkey tells us nothing about what was said, so "Stop." stays.
  assert.equal(await pasteAfterStop({ closePhrase: false }), "Take all the items home. Stop.");
});

test("AudioEngine caches device choice and disables software AEC for headsets", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const constraintsSeen = [];
  let chooseCalls = 0;
  let currentLabel = "Default - Headset (soundcore Q20i) (Bluetooth)";
  const restore = installBrowserAudioStubs({
    getUserMedia: async (constraints) => {
      constraintsSeen.push(constraints);
      return createStream(createTrack(), currentLabel);
    },
    AudioContext: createAudioContextClass(),
  });

  try {
    const engine = new AudioEngine({
      chooseDevice: async () => {
        chooseCalls += 1;
        return { deviceId: "default", label: currentLabel };
      },
      setPreferredDeviceId: () => {},
      onDiagnostics: () => {},
    });

    await engine.refreshDeviceSelection();
    assert.equal(chooseCalls, 1);

    await engine.ensureStream();
    assert.equal(chooseCalls, 1);
    assert.equal(constraintsSeen[0].audio.echoCancellation, false);

    currentLabel = "Desk Microphone";
    engine.invalidateDeviceCache();
    await engine.ensureStream({ forceRefresh: true });
    assert.equal(chooseCalls, 2);
    assert.equal(constraintsSeen[1].audio.echoCancellation, true);

    await engine.releaseStream();
  } finally {
    restore();
  }
});

test("chooseBestAudioInputDevice ignores bare Default when a named headset exists", async () => {
  const { chooseBestAudioInputDevice } = await import("../src/renderer/core/device-manager.js");
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const previousLocalStorage = globalThis.localStorage;

  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      mediaDevices: {
        enumerateDevices: async () => [
          { kind: "audioinput", deviceId: "default", label: "Default" },
          { kind: "audioinput", deviceId: "q20i-id", label: "Headset (soundcore Q20i) (Bluetooth)" },
        ],
      },
    },
  });
  globalThis.localStorage = {
    getItem: () => "default",
    setItem: () => {},
  };

  try {
    const chosen = await chooseBestAudioInputDevice();
    assert.equal(chosen.deviceId, "q20i-id");
  } finally {
    if (previousNavigator) {
      Object.defineProperty(globalThis, "navigator", previousNavigator);
    } else {
      delete globalThis.navigator;
    }
    globalThis.localStorage = previousLocalStorage;
  }
});

test("RecorderController keeps a live mic warm across rapid dictations and releases when idle", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  const previousMediaRecorder = globalThis.MediaRecorder;
  let ensureStreamCalls = 0;
  let releaseCalls = 0;
  let live = false;

  class FakeMediaRecorder {
    constructor(stream) {
      this.stream = stream;
      this.state = "inactive";
    }
    start() {
      this.state = "recording";
    }
    requestData() {}
    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([new Uint8Array(1500)]) });
      this.onstop?.();
    }
  }
  globalThis.MediaRecorder = FakeMediaRecorder;

  try {
    const controller = new RecorderController(createControllerDeps({
      micIdleReleaseMs: 40,
      audioEngine: {
        hasLiveStream() {
          return live;
        },
        async ensureStream() {
          if (!live) {
            ensureStreamCalls += 1;
            live = true;
          }
          return { getTracks: () => [{ readyState: "live" }] };
        },
        async releaseStream() {
          live = false;
          releaseCalls += 1;
        },
      },
    }));

    await controller.startRecording();
    assert.equal(ensureStreamCalls, 1);
    controller.stopRecording();
    await waitFor(() => assert.equal(controller.getState(), STATES.IDLE));
    assert.equal(releaseCalls, 0);

    await controller.startRecording();
    assert.equal(ensureStreamCalls, 1);
    controller.stopRecording();
    await waitFor(() => assert.equal(controller.getState(), STATES.IDLE));

    await waitFor(() => assert.equal(releaseCalls, 1), 500);
  } finally {
    globalThis.MediaRecorder = previousMediaRecorder;
  }
});

test("RecorderController re-acquires a dropped stream during checkpoint rotation without losing the segment", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  const previousMediaRecorder = globalThis.MediaRecorder;
  let trackReadyState = "live";
  let ensureStreamCalls = 0;
  const checkpointBuffers = [];

  class FakeMediaRecorder {
    constructor(stream) {
      this.stream = stream;
      this.state = "inactive";
    }
    start() {
      if (!this.stream.getTracks().some((t) => t.readyState === "live")) {
        throw new Error("no live tracks");
      }
      this.state = "recording";
    }
    requestData() {}
    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([new Uint8Array(1500)]) });
      this.onstop?.();
    }
  }
  globalThis.MediaRecorder = FakeMediaRecorder;

  try {
    const controller = new RecorderController(createControllerDeps({
      audioEngine: {
        hasLiveStream: () => trackReadyState === "live",
        async ensureStream() {
          ensureStreamCalls += 1;
          trackReadyState = "live";
          return {
            getTracks: () => [{ readyState: trackReadyState }],
          };
        },
        async releaseStream() {},
      },
      transcribeCheckpoint: async (buffer, options) => {
        checkpointBuffers.push({ index: options.index, bytes: buffer.byteLength });
        return { ok: true, text: `part ${options.index}` };
      },
    }));

    await controller.startRecording();
    assert.equal(ensureStreamCalls, 1);
    trackReadyState = "ended";

    await controller._rotateSegmentForCheckpoint();

    assert.equal(ensureStreamCalls, 2);
    assert.equal(checkpointBuffers.length, 1);
    assert.equal(controller.getState(), STATES.RECORDING);
    await controller.dismissWindowNow();
  } finally {
    globalThis.MediaRecorder = previousMediaRecorder;
  }
});

test("chooseBestAudioInputDevice prefers a wired mic over a stored Bluetooth headset", async () => {
  const { chooseBestAudioInputDevice } = await import("../src/renderer/core/device-manager.js");
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const previousLocalStorage = globalThis.localStorage;

  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      mediaDevices: {
        enumerateDevices: async () => [
          { kind: "audioinput", deviceId: "default", label: "Default - Headset (soundcore Q20i) (Bluetooth)" },
          { kind: "audioinput", deviceId: "q20i-id", label: "Headset (soundcore Q20i) (Bluetooth)" },
          { kind: "audioinput", deviceId: "usb-id", label: "Microphone (USB Audio Device)" },
        ],
      },
    },
  });
  globalThis.localStorage = { getItem: () => "default", setItem: () => {} };

  try {
    const chosen = await chooseBestAudioInputDevice();
    assert.equal(chosen.deviceId, "usb-id");
  } finally {
    if (previousNavigator) {
      Object.defineProperty(globalThis, "navigator", previousNavigator);
    } else {
      delete globalThis.navigator;
    }
    globalThis.localStorage = previousLocalStorage;
  }
});

test("RecorderController closes a Bluetooth mic as soon as recording stops", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  const previousMediaRecorder = globalThis.MediaRecorder;
  let releaseCalls = 0;
  let live = false;

  class FakeMediaRecorder {
    constructor(stream) {
      this.stream = stream;
      this.state = "inactive";
    }
    start() {
      this.state = "recording";
    }
    requestData() {}
    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([new Uint8Array(1500)]) });
      this.onstop?.();
    }
  }
  globalThis.MediaRecorder = FakeMediaRecorder;

  try {
    const controller = new RecorderController(createControllerDeps({
      micIdleReleaseMs: 20000,
      audioEngine: {
        hasLiveStream: () => live,
        isBluetoothActive: () => true,
        async ensureStream() {
          live = true;
          return { getTracks: () => [{ readyState: "live" }] };
        },
        async releaseStream() {
          live = false;
          releaseCalls += 1;
        },
      },
    }));

    await controller.startRecording();
    controller.stopRecording();
    await waitFor(() => assert.equal(controller.getState(), STATES.IDLE));
    assert.equal(releaseCalls, 1);
    assert.equal(live, false);
  } finally {
    globalThis.MediaRecorder = previousMediaRecorder;
  }
});

test("isBluetoothLabel recognizes Windows Bluetooth endpoint names", async () => {
  const { isBluetoothLabel } = await import("../src/renderer/core/audio-engine.js");
  assert.equal(isBluetoothLabel("Default - Headset (soundcore Q20i) (Bluetooth)"), true);
  assert.equal(isBluetoothLabel("Headset Microphone (Bose Revolve II SoundLink Hands-Free AG Audio)"), true);
  assert.equal(isBluetoothLabel("Microphone (Realtek(R) Audio)"), false);
  assert.equal(isBluetoothLabel("Microphone (USB Audio Device)"), false);
});

test("AudioEngine can hand over the stream before the audio graph is ready", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const track = createTrack();
  let finishResume;
  const contextOptions = [];
  class SlowAudioContext {
    constructor(options) {
      contextOptions.push(options);
      this.state = "suspended";
    }
    createAnalyser() {
      return { fftSize: 2048 };
    }
    createMediaStreamSource() {
      return { connect() {} };
    }
    resume() {
      return new Promise((resolve) => {
        finishResume = () => {
          this.state = "running";
          resolve();
        };
      });
    }
    async close() {
      this.state = "closed";
    }
  }
  const restore = installBrowserAudioStubs({
    getUserMedia: async () => createStream(track),
    AudioContext: SlowAudioContext,
  });

  try {
    const engine = new AudioEngine({
      chooseDevice: async () => ({ deviceId: "bt", label: "Headset (soundcore Q20i) (Bluetooth)" }),
      setPreferredDeviceId: () => {},
      onDiagnostics: () => {},
    });

    const stream = await engine.ensureStream({ waitForGraph: false });
    assert.equal(stream.getTracks()[0], track);
    assert.equal(engine.getAnalyser(), null, "the analyser is still being built");
    assert.deepEqual(contextOptions[0], { sinkId: { type: "none" } });

    await waitFor(() => assert.equal(typeof finishResume, "function"));
    finishResume();
    await waitFor(() => assert.ok(engine.getAnalyser()));
    assert.equal(track.stopped, false);
  } finally {
    restore();
  }
});

test("AudioEngine keeps recording when a background audio graph fails", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const track = createTrack();
  const diagnostics = [];
  const restore = installBrowserAudioStubs({
    getUserMedia: async () => createStream(track),
    AudioContext: createAudioContextClass({ failSource: true }),
  });

  try {
    const engine = new AudioEngine({
      chooseDevice: async () => ({ deviceId: "desk-mic", label: "Desk Mic" }),
      setPreferredDeviceId: () => {},
      onDiagnostics: (event) => diagnostics.push(event.type),
    });

    await engine.ensureStream({ waitForGraph: false });
    await waitFor(() => assert.ok(diagnostics.includes("mic-graph-error")));
    assert.equal(track.stopped, false);
    assert.equal(engine.hasLiveStream(), true);
    assert.equal(engine.getAnalyser(), null);
  } finally {
    restore();
  }
});

test("AudioEngine ignores a graph that finishes after the stream was released", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const contexts = [];
  let finishResume;
  class SlowAudioContext {
    constructor() {
      this.state = "suspended";
      contexts.push(this);
    }
    createAnalyser() {
      return {};
    }
    createMediaStreamSource() {
      return { connect() {} };
    }
    resume() {
      return new Promise((resolve) => {
        finishResume = resolve;
      });
    }
    async close() {
      this.state = "closed";
    }
  }
  const restore = installBrowserAudioStubs({
    getUserMedia: async () => createStream(createTrack()),
    AudioContext: SlowAudioContext,
  });

  try {
    const engine = new AudioEngine({
      chooseDevice: async () => ({ deviceId: "desk-mic", label: "Desk Mic" }),
      setPreferredDeviceId: () => {},
      onDiagnostics: () => {},
    });
    await engine.ensureStream({ waitForGraph: false });
    await waitFor(() => assert.equal(typeof finishResume, "function"));
    await engine.releaseStream();
    finishResume();
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(engine.getAnalyser(), null);
    assert.equal(engine.audioContext, null);
    assert.equal(contexts[0].state, "closed");
  } finally {
    restore();
  }
});

function installTrackProcessor(frames) {
  const previous = globalThis.MediaStreamTrackProcessor;
  const state = { cancelled: false };
  globalThis.MediaStreamTrackProcessor = class {
    constructor() {
      let index = 0;
      this.readable = {
        getReader: () => ({
          read: () => {
            if (index < frames.length) {
              const samples = frames[index++];
              return Promise.resolve({
                done: false,
                value: {
                  numberOfFrames: samples.length,
                  copyTo(target) {
                    target.set(samples);
                  },
                  close() {},
                },
              });
            }
            return new Promise(() => {});
          },
          cancel: async () => {
            state.cancelled = true;
          },
        }),
      };
    }
  };
  return { state, restore: () => { globalThis.MediaStreamTrackProcessor = previous; } };
}

function createCloneableStream() {
  const clone = { stopped: false, stop() { this.stopped = true; } };
  const track = { readyState: "live", label: "Headset", clone: () => clone, stop() {} };
  return { clone, stream: { getTracks: () => [track], getAudioTracks: () => [track] } };
}

test("AudioEngine waitForFirstAudio skips silent frames and stops its clone", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const processor = installTrackProcessor([new Float32Array(4), new Float32Array(4), Float32Array.from([0, 0.01, 0, 0])]);
  try {
    const engine = new AudioEngine({ chooseDevice: async () => null, setPreferredDeviceId: () => {} });
    const { clone, stream } = createCloneableStream();
    assert.equal(await engine.waitForFirstAudio(stream, 1000), true);
    assert.equal(clone.stopped, true);
    assert.equal(processor.state.cancelled, true);
  } finally {
    processor.restore();
  }
});

test("AudioEngine waitForFirstAudio gives up after the timeout", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const processor = installTrackProcessor([new Float32Array(4)]);
  try {
    const engine = new AudioEngine({ chooseDevice: async () => null, setPreferredDeviceId: () => {} });
    const { clone, stream } = createCloneableStream();
    assert.equal(await engine.waitForFirstAudio(stream, 30), false);
    assert.equal(clone.stopped, true);
  } finally {
    processor.restore();
  }
});

test("RecorderController records at once on a cold mic and turns red on the first sound", async () => {
  const { RecorderController, STATES } = await import("../src/renderer/core/recorder-controller.js");
  const previousMediaRecorder = globalThis.MediaRecorder;
  const statuses = [];
  let recorderStarted = false;
  let soundArrived;
  let ensureOptions;

  class FakeMediaRecorder {
    constructor() {
      this.state = "inactive";
    }
    start() {
      this.state = "recording";
      recorderStarted = true;
    }
    requestData() {}
    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([new Uint8Array(1500)]) });
      this.onstop?.();
    }
  }
  globalThis.MediaRecorder = FakeMediaRecorder;

  try {
    const controller = new RecorderController(createControllerDeps({
      updateStatus: (text) => statuses.push(text),
      audioEngine: {
        hasLiveStream: () => false,
        async ensureStream(options) {
          ensureOptions = options;
          return { getTracks: () => [{ readyState: "live" }] };
        },
        waitForFirstAudio: () => new Promise((resolve) => {
          soundArrived = resolve;
        }),
        async releaseStream() {},
      },
    }));

    await controller.startRecording();
    assert.deepEqual(ensureOptions, { waitForGraph: false });
    assert.equal(controller.getState(), STATES.RECORDING);
    assert.equal(recorderStarted, true, "capture starts before the first sound");
    assert.equal(statuses.at(-1), "Connecting mic...");

    controller.updateRecordingStatus();
    assert.equal(statuses.at(-1), "Connecting mic...", "the timer does not paint over it");

    soundArrived(true);
    await waitFor(() => assert.equal(statuses.at(-1), "Recording..."));

    controller.stopRecording();
    await waitFor(() => assert.equal(controller.getState(), STATES.IDLE));
  } finally {
    globalThis.MediaRecorder = previousMediaRecorder;
  }
});

test("AudioEngine releaseStream stops a first-audio probe still waiting", async () => {
  const { AudioEngine } = await import("../src/renderer/core/audio-engine.js");
  const processor = installTrackProcessor([new Float32Array(4)]);
  try {
    const engine = new AudioEngine({ chooseDevice: async () => null, setPreferredDeviceId: () => {} });
    const { clone, stream } = createCloneableStream();
    const probe = engine.waitForFirstAudio(stream, 200);
    probe.catch(() => {});
    await new Promise((resolve) => setTimeout(resolve, 10));
    await engine.releaseStream();
    assert.equal(clone.stopped, true, "the headset mic is not held open by the probe");
  } finally {
    processor.restore();
  }
});
