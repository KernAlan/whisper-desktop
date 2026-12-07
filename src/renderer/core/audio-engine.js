import { formatError, serializeError } from "./error-utils.js";

function isPermissionError(error) {
  return (
    error?.name === "NotAllowedError" ||
    error?.name === "SecurityError" ||
    error?.name === "PermissionDeniedError"
  );
}

function isHeadsetLabel(label = "") {
  return /\b(headset|headphones|earphone|earphones|airpods|buds|hands-free)\b/i.test(
    String(label || "")
  );
}

// A classic Bluetooth headset cannot carry stereo music (A2DP) and its mic
// (HFP) at once: opening the mic flips Windows to the "Headset" endpoint and
// music drops to mono phone quality until the mic is closed again.
export function isBluetoothLabel(label = "") {
  return /bluetooth|hands-free|\bAG Audio\b/i.test(String(label || ""));
}

function createAudioConstraints(deviceId, label = "") {
  // Bluetooth HFP headsets already run echo cancellation in hardware; disabling
  // WebRTC's software AEC avoids a render-loopback tap across A2DP/HFP switches.
  const audioOptions = {
    noiseSuppression: true,
    echoCancellation: !isHeadsetLabel(label),
    autoGainControl: true,
  };

  if (deviceId && deviceId !== "default") {
    audioOptions.deviceId = { exact: deviceId };
  }

  return { audio: audioOptions };
}

// The analyser only reads the mic, so the context needs no speakers. A silent
// sink keeps it from opening the default output, which on a Bluetooth headset
// is the endpoint Windows is switching from A2DP to HFP as the mic opens.
function createAnalysisContext() {
  const AudioContextClass = window.AudioContext || window.webkitAudioContext;
  try {
    return new AudioContextClass({ sinkId: { type: "none" } });
  } catch {
    return new AudioContextClass();
  }
}

function frameHasSound(frame) {
  const frames = Number(frame?.numberOfFrames) || 0;
  if (!frames || typeof frame.copyTo !== "function") return true;
  try {
    const samples = new Float32Array(frames);
    frame.copyTo(samples, { planeIndex: 0, format: "f32-planar" });
    return samples.some((value) => value !== 0);
  } catch {
    return true;
  }
}

export class AudioEngine {
  constructor({ chooseDevice, setPreferredDeviceId, onDiagnostics }) {
    this.chooseDevice = chooseDevice;
    this.setPreferredDeviceId = setPreferredDeviceId;
    this.onDiagnostics = typeof onDiagnostics === "function" ? onDiagnostics : () => {};
    this.audioContext = null;
    this.analyser = null;
    this.mediaSource = null;
    this.pcmTap = null;
    this.activeStream = null;
    this.activeDevice = null;
    this.cachedSelectedDevice = null;
    this.ensureStreamPromise = null;
    this.graphPromise = null;
    this.firstAudioProbes = new Set();
  }

  invalidateDeviceCache() {
    this.cachedSelectedDevice = null;
  }

  hasLiveStream() {
    return Boolean(
      this.activeStream?.getTracks?.().some((track) => track.readyState === "live")
    );
  }

  async refreshDeviceSelection() {
    const selectedDevice = await this.chooseDevice();
    this.cachedSelectedDevice = selectedDevice || null;
    if (!selectedDevice) {
      this.activeDevice = null;
      return null;
    }

    this.activeDevice = {
      id: selectedDevice.deviceId || "default",
      label: selectedDevice.label || "default input",
    };
    this.setPreferredDeviceId(this.activeDevice.id);
    return this.activeDevice;
  }

  // waitForGraph: false returns as soon as the mic delivers a stream, and
  // builds the analyser in the background. Recording needs only the stream;
  // the waveform and silence detection tolerate a missing analyser.
  async ensureStream({ forceRefresh = false, waitForGraph = true } = {}) {
    if (!forceRefresh && this.hasLiveStream()) {
      if (waitForGraph) await this._awaitGraph();
      if (this.audioContext?.state === "suspended" && typeof this.audioContext.resume === "function") {
        await this.audioContext.resume();
      }
      return this.activeStream;
    }

    if (this.ensureStreamPromise) {
      if (!forceRefresh) {
        const stream = await this.ensureStreamPromise;
        if (waitForGraph) await this._awaitGraph();
        return stream;
      }
      await this.ensureStreamPromise.catch(() => {});
    }

    this.ensureStreamPromise = this._openStream({ forceRefresh }).finally(() => {
      this.ensureStreamPromise = null;
    });
    const stream = await this.ensureStreamPromise;
    if (waitForGraph) await this._awaitGraph();
    return stream;
  }

  // A caller that needs the audio graph (the wake detector's PCM tap) treats
  // a failed graph as a failed stream, as before the graph moved off the
  // critical path.
  async _awaitGraph() {
    const graph = this.graphPromise;
    if (!graph) return;
    try {
      await graph;
    } catch (error) {
      if (this.graphPromise === graph) await this.releaseStream();
      throw error;
    }
  }

  async _openStream({ forceRefresh = false } = {}) {
    if (!forceRefresh && this.hasLiveStream()) {
      return this.activeStream;
    }

    const selectedDevice = !forceRefresh && this.cachedSelectedDevice
      ? this.cachedSelectedDevice
      : await this.chooseDevice();
    this.cachedSelectedDevice = selectedDevice || null;
    const deviceId = selectedDevice?.deviceId;
    const constraints = createAudioConstraints(deviceId, selectedDevice?.label);

    await this.releaseStream();

    let usedFallbackDevice = false;
    try {
      this.activeStream = await navigator.mediaDevices.getUserMedia(constraints);
    } catch (error) {
      this.cachedSelectedDevice = null;
      this.onDiagnostics({
        type: "mic-stream-error",
        stage: deviceId ? "selected-device" : "default-device",
        label: selectedDevice?.label || "default input",
        deviceId: deviceId || "default",
        error: serializeError(error),
      });

      if (!deviceId || isPermissionError(error)) {
        throw error;
      }

      console.warn(`Selected microphone failed; retrying default input. ${formatError(error)}`);
      usedFallbackDevice = true;
      this.activeStream = await navigator.mediaDevices.getUserMedia(
        createAudioConstraints(null, selectedDevice?.label)
      );
    }

    const activeTrack = this.activeStream.getAudioTracks()[0];
    this.activeDevice = {
      id: usedFallbackDevice ? "default" : selectedDevice?.deviceId || "default",
      label: activeTrack?.label || (usedFallbackDevice ? "default input" : selectedDevice?.label) || "default input",
    };
    this.setPreferredDeviceId(this.activeDevice.id);
    this.onDiagnostics({
      type: "mic-selected",
      label: this.activeDevice.label,
      deviceId: this.activeDevice.id,
    });

    const graph = this._buildGraph(this.activeStream);
    this.graphPromise = graph;
    graph.catch((error) => {
      if (this.graphPromise !== graph) return;
      this.onDiagnostics({
        type: "mic-graph-error",
        label: this.activeDevice?.label || "default input",
        error: serializeError(error),
      });
    });

    return this.activeStream;
  }

  async _buildGraph(stream) {
    const previous = this.audioContext;
    this.audioContext = null;
    if (previous && previous.state !== "closed") {
      await previous.close().catch(() => {});
    }
    if (this.activeStream !== stream) return;

    const context = createAnalysisContext();
    this.audioContext = context;
    const current = () => this.activeStream === stream && this.audioContext === context;
    try {
      const analyser = context.createAnalyser();
      const source = context.createMediaStreamSource(stream);
      source.connect(analyser);
      if (context.state === "suspended") {
        if (typeof context.resume !== "function") {
          throw new Error("The local audio context could not be resumed.");
        }
        await context.resume();
      }
      if (!current()) throw new Error("stale audio graph");
      this.analyser = analyser;
      this.mediaSource = source;
    } catch (error) {
      if (this.audioContext === context) this.audioContext = null;
      if (context.state !== "closed") await context.close().catch(() => {});
      if (error?.message === "stale audio graph") return;
      throw error;
    }
  }

  // Resolves true when the stream delivers its first non-silent frame, false
  // on timeout or when the platform cannot tell. A Bluetooth headset may hand
  // over a live stream before its hands-free link carries sound.
  async waitForFirstAudio(stream = this.activeStream, timeoutMs = 3000) {
    const track = stream?.getAudioTracks?.()[0];
    if (
      !track ||
      typeof track.clone !== "function" ||
      typeof globalThis.MediaStreamTrackProcessor !== "function"
    ) {
      return false;
    }
    let clone = null;
    let reader = null;
    let timer = null;
    try {
      clone = track.clone();
      // releaseStream stops the probe too: a clone left running would hold a
      // Bluetooth headset in hands-free mode after the recording ends.
      this.firstAudioProbes.add(clone);
      reader = new globalThis.MediaStreamTrackProcessor({ track: clone }).readable.getReader();
      const timeout = new Promise((resolve) => {
        timer = setTimeout(() => resolve({ timedOut: true }), timeoutMs);
      });
      for (;;) {
        const result = await Promise.race([reader.read(), timeout]);
        if (result.timedOut || result.done) return false;
        const frame = result.value;
        try {
          if (frameHasSound(frame)) return true;
        } finally {
          frame?.close?.();
        }
      }
    } catch {
      return false;
    } finally {
      clearTimeout(timer);
      reader?.cancel?.().catch?.(() => {});
      clone?.stop?.();
      this.firstAudioProbes.delete(clone);
    }
  }

  async releaseStream() {
    this.graphPromise = null;
    this.firstAudioProbes.forEach((clone) => clone.stop?.());
    this.firstAudioProbes.clear();
    this.stopPcmTap();
    if (this.activeStream) {
      this.activeStream.getTracks().forEach((track) => track.stop());
      this.activeStream = null;
    }
    this.analyser = null;
    this.mediaSource = null;

    if (this.audioContext && this.audioContext.state !== "closed") {
      const context = this.audioContext;
      this.audioContext = null;
      await context.close();
    } else {
      this.audioContext = null;
    }
  }

  getAnalyser() {
    return this.analyser;
  }

  startPcmTap(onSamples) {
    this.stopPcmTap();
    if (!this.audioContext || !this.mediaSource || typeof onSamples !== "function") {
      throw new Error("Audio stream is not ready for local audio processing.");
    }
    if (typeof this.audioContext.createScriptProcessor !== "function") {
      throw new Error("This platform does not expose a local PCM audio tap.");
    }

    const processor = this.audioContext.createScriptProcessor(4096, 1, 1);
    const mute = this.audioContext.createGain();
    mute.gain.value = 0;
    processor.onaudioprocess = (event) => {
      const input = event.inputBuffer?.getChannelData?.(0);
      if (input?.length) onSamples(new Float32Array(input));
    };
    this.mediaSource.connect(processor);
    processor.connect(mute);
    mute.connect(this.audioContext.destination);
    this.pcmTap = { processor, mute };
    return true;
  }

  stopPcmTap() {
    if (!this.pcmTap) return;
    const { processor, mute } = this.pcmTap;
    processor.onaudioprocess = null;
    this.mediaSource?.disconnect?.(processor);
    processor.disconnect?.();
    mute.disconnect?.();
    this.pcmTap = null;
  }

  isBluetoothActive() {
    const label =
      this.activeStream?.getAudioTracks?.()[0]?.label ||
      this.activeDevice?.label ||
      this.cachedSelectedDevice?.label ||
      "";
    return isBluetoothLabel(label);
  }

  getActiveDevice() {
    return this.activeDevice || { id: "default", label: "default input" };
  }
}
