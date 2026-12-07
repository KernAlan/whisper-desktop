class DiagnosticsService {
  constructor(config, logger, { transcriptStore } = {}) {
    this.config = config;
    this.logger = logger || console;
    this.printed = false;
    this._readySummaryPrinted = false;
    this._bootStart = Date.now();
    this._micLabel = null;
    this._deviceCount = 0;
    this.pipelineSamples = [];
    this.transcribeSamples = [];
    this.preprocessSamples = [];
    this.pasteSamples = [];
    this.summaryEvery = 10;
    this.transcriptHistory = [];
    this.lastCommand = null;
    this._transcriptListener = null;
    this.transcriptStore = transcriptStore || null;
    this.apiKeyConfigured = Boolean(config.transcription.apiKey);
  }

  setApiKeyConfigured(configured) {
    this.apiKeyConfigured = Boolean(configured);
  }

  printStartup({ logFilePath = "", appVersion = "" } = {}) {
    if (this.printed) return;
    this.printed = true;

    const dim = (s) => `\x1b[2m${s}\x1b[0m`;
    const bold = (s) => `\x1b[1m${s}\x1b[0m`;
    const green = (s) => `\x1b[32m${s}\x1b[0m`;
    const red = (s) => `\x1b[31m${s}\x1b[0m`;
    const cyan = (s) => `\x1b[36m${s}\x1b[0m`;

    const kv = (label, value) => `  ${dim(label.padEnd(18))} ${value}`;
    const shortPath = (value) => {
      const text = String(value || "");
      if (text.length <= 40) return text;
      return `...${text.slice(-37)}`;
    };

    const hasApiKey = this.apiKeyConfigured;

    this.logger.log("");
    this.logger.log(`  ${bold("Whisper Desktop")} ${dim(`v${appVersion || "?"}`)}`);
    this.logger.log("");
    this.logger.log(kv("Hotkey", cyan(this.config.shortcut)));
    this.logger.log(kv("Model", this.config.transcription.model));
    this.logger.log(kv("Fallback", this.config.transcription.fallbackModel));
    this.logger.log(kv("Timeout", `${this.config.transcription.timeoutMs}ms`));
    this.logger.log(kv("Queue", String(this.config.transcription.maxQueue)));
    this.logger.log(kv("API Key", hasApiKey ? green("ok") : red("MISSING")));
    this.logger.log(kv("Platform", `${process.platform} (${process.arch})`));
    this.logger.log(kv("Runtime", dim(`Node ${process.version} | Electron ${process.versions.electron}`)));
    this.logger.log(kv("Log", dim(shortPath(logFilePath || "n/a"))));
    this.logger.log("");
  }

  logRendererPayload(payload) {
    if (!payload || typeof payload !== "object") return;
    const type = payload.type || "unknown";
    if (type === "mic-selected") {
      this._micLabel = String(payload.label || "unknown").replace(/\s+/g, " ").slice(0, 64);
      this._tryPrintReadySummary();
      return;
    }
    if (type === "mic-refresh") {
      const error = payload.error
        ? ` error="${payload.error.name || "Error"}: ${payload.error.message || "unknown"}"`
        : "";
      this.logger.log(
        `[AUDIO] refresh=${payload.status || "unknown"} selected="${payload.label || "unknown"}"${error}`
      );
      return;
    }
    if (type === "mic-stream-error" || type === "mic-init-error") {
      const error = payload.error || {};
      const suffix = error.constraint ? ` constraint=${error.constraint}` : "";
      this.logger.warn(
        `[AUDIO] ${type} stage=${payload.stage || "startup"} device="${payload.label || payload.deviceId || "unknown"}" error="${error.name || "Error"}: ${error.message || "unknown"}"${suffix}`
      );
      return;
    }
    if (type === "mic-start") {
      const sound = payload.firstSoundMs === undefined
        ? ""
        : ` firstSound=${Number(payload.firstSoundMs) || 0}ms${payload.heard ? "" : " (no sound detected)"}`;
      this.logger.log(
        `[AUDIO] start warm=${Boolean(payload.warm)} stream=${Number(payload.streamMs) || 0}ms${sound}`
      );
      return;
    }
    if (type === "mic-graph-error") {
      const error = payload.error || {};
      this.logger.warn(
        `[AUDIO] mic-graph-error device="${payload.label || "unknown"}" error="${error.name || "Error"}: ${error.message || "unknown"}" (recording continues without the level meter)`
      );
      return;
    }
    if (type === "paste-failed") {
      this.logger.warn(
        `[PASTE] failed mode=${payload.mode || "unknown"} chars=${payload.chars || 0} error="${payload.error || "unknown"}"`
      );
      return;
    }
    if (type === "recovery-saved") {
      this.logger.warn(
        `[Recovery] saved target=${payload.target || "unknown"} files=${payload.count || 0} partialChars=${payload.partialChars || 0}`
      );
      return;
    }
    if (type === "api-key-missing") {
      this.logger.warn("[Config] Groq API key is not configured; transcription is blocked.");
      return;
    }
    if (type === "preview-degraded") {
      this.logger.warn(`[Preview] degraded error="${payload.error || "unknown"}"`);
      return;
    }
    if (type === "audio-devices") {
      this._deviceCount = Number.isFinite(payload.count) ? payload.count : 0;
      this._tryPrintReadySummary();
      return;
    }
    if (type === "pipeline-latency") {
      this.logger.log(
        `[PERF] pipeline=${payload.totalMs}ms pre=${payload.preprocessMs || 0}ms tx=${payload.transcribeMs}ms polish=${payload.polishMs || 0}ms paste=${payload.pasteMs || 0}ms chunks=${payload.pasteChunks || 0} restore=${payload.restoreMs || 0}ms mode=${payload.clipboardRestoreMode || "unknown"} bytes=${payload.bytes}`
      );
      if (Number.isFinite(payload.totalMs)) {
        this.pipelineSamples.push(Number(payload.totalMs));
      }
      if (Number.isFinite(payload.preprocessMs)) {
        this.preprocessSamples.push(Number(payload.preprocessMs));
      }
      if (Number.isFinite(payload.pasteMs)) {
        this.pasteSamples.push(Number(payload.pasteMs));
      }

      const transcriptText = typeof payload.outputText === "string" && payload.outputText.trim()
        ? payload.outputText
        : payload.transcript;
      if (transcriptText && typeof transcriptText === "string") {
        const entry = {
          id: payload.transactionId,
          text: transcriptText,
          rawText: typeof payload.transcript === "string" && payload.transcript.trim()
            ? payload.transcript
            : transcriptText,
          finalText: transcriptText,
          timestamp: Date.now(),
          durationMs: payload.transcribeMs || 0,
          bytes: payload.bytes || 0,
          pasteOk: payload.pasteOk,
          mode: payload.commandInstruction ? "command" : "dictation",
          target: payload.targetContext,
          paste: {
            ok: payload.pasteOk === true,
            chunks: payload.pasteChunks || 0,
            pasteMs: payload.pasteMs || 0,
            restoreMs: payload.restoreMs || 0,
            targetRestored: payload.targetRestored === true,
          },
          polished: payload.polished === true,
        };
        this.transcriptHistory.push(entry);
        if (this.transcriptHistory.length > 50) {
          this.transcriptHistory.shift();
        }
        const label = payload.polished ? "Transcript polished" : "Transcript";
        this.logger.log(`[${label}] ${transcriptText.length} chars saved locally`);
        if (this._transcriptListener) {
          try { this._transcriptListener(entry); } catch (_) { /* ignore */ }
        }
        if (this.transcriptStore) {
          this.transcriptStore.save(entry).catch((error) => {
            this.logger.warn(`[TranscriptStore] Failed to save transcript: ${error.message}`);
          });
        }
      }

      if (payload.commandInstruction && typeof payload.commandInstruction === "string") {
        this.lastCommand = {
          timestamp: Date.now(),
          instruction: payload.commandInstruction,
          selectedChars: payload.commandSelectedChars || 0,
          selectionOk: payload.commandSelectionOk !== false,
          outputChars: payload.commandOutputChars || 0,
          pasteOk: payload.pasteOk,
        };
        this.logger.log(
          `[Command] instructionChars=${payload.commandInstruction.length} selectedChars=${payload.commandSelectedChars || 0} selectionOk=${payload.commandSelectionOk !== false} outputChars=${payload.commandOutputChars || 0}`
        );
      }

      this.maybePrintPerfSummary();
      return;
    }
    this.logger.log(`[Renderer] ${JSON.stringify(payload)}`);
  }

  _tryPrintReadySummary() {
    if (this._readySummaryPrinted) return;
    if (!this._micLabel) return;
    this._readySummaryPrinted = true;

    // Small delay to let audio-devices event arrive too
    setTimeout(() => this._printReadySummary(), 200);
  }

  _printReadySummary() {
    const bootMs = Date.now() - this._bootStart;
    const green = (s) => `\x1b[32m${s}\x1b[0m`;
    const dim = (s) => `\x1b[2m${s}\x1b[0m`;
    const bold = (s) => `\x1b[1m${s}\x1b[0m`;

    const micShort = this._micLabel.length > 40
      ? this._micLabel.slice(0, 37) + "..."
      : this._micLabel;

    const hasKey = this.apiKeyConfigured;

    const parts = [];
    parts.push(`${green("Ready.")} Booted in ~${bootMs}ms.`);
    if (this._deviceCount > 0) {
      parts.push(`Mic: ${micShort} ${dim(`(${this._deviceCount} available)`)}`);
    } else {
      parts.push(`Mic: ${micShort}`);
    }
    if (!hasKey) {
      parts.push(`\x1b[31mNo API key set — transcription will fail.\x1b[0m`);
    }
    parts.push(`Hit ${bold(this.config.shortcut)} to record, or type ${bold("help")} for commands.`);

    this.logger.log("");
    parts.forEach((p) => this.logger.log(`  ${p}`));
    this.logger.log("");
  }

  logTranscriptionMetric(metric) {
    if (!metric || !Number.isFinite(metric.durationMs)) return;
    this.transcribeSamples.push(Number(metric.durationMs));
    this.maybePrintPerfSummary();
  }

  percentile(values, p) {
    if (!values.length) return 0;
    const sorted = values.slice().sort((a, b) => a - b);
    const idx = Math.max(0, Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1));
    return sorted[idx];
  }

  getTranscriptHistory(n) {
    if (!n || n >= this.transcriptHistory.length) return this.transcriptHistory.slice();
    return this.transcriptHistory.slice(-n);
  }

  getLastCommand() {
    return this.lastCommand;
  }

  suggestDictionaryTerms(existingTerms = [], limit = 12) {
    const existing = new Set(
      (existingTerms || []).map((term) => String(term || "").toLowerCase())
    );
    const commonWords = new Set([
      "The", "This", "That", "There", "These", "Those", "Then", "When", "Where", "What",
      "Why", "How", "And", "But", "For", "With", "From", "Into", "About", "Okay", "So",
      "I", "We", "You", "They", "He", "She", "It", "A", "An", "To", "Of", "In", "On",
    ]);
    const scores = new Map();

    for (const entry of this.transcriptHistory.slice(-10)) {
      const text = entry.text || "";
      const matches = text.match(/\b[A-Za-z][A-Za-z0-9'._-]{1,}\b/g) || [];
      for (const token of matches) {
        const cleaned = token.replace(/^['._-]+|['._-]+$/g, "");
        if (cleaned.length < 3 || commonWords.has(cleaned)) continue;
        if (existing.has(cleaned.toLowerCase())) continue;

        const isAcronym = /^[A-Z0-9]{2,}$/.test(cleaned) && /[A-Z]/.test(cleaned);
        const isProper = /^[A-Z][a-z]+(?:[A-Z][A-Za-z0-9]+)?$/.test(cleaned);
        const isProductLike = /[a-z][A-Z]|[A-Za-z]+\d|\d[A-Za-z]+|[-_.]/.test(cleaned);
        if (!isAcronym && !isProper && !isProductLike) continue;

        const current = scores.get(cleaned) || 0;
        scores.set(cleaned, current + (isAcronym ? 3 : isProductLike ? 2 : 1));
      }
    }

    return [...scores.entries()]
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .slice(0, limit)
      .map(([term]) => term);
  }

  setTranscriptListener(fn) {
    this._transcriptListener = typeof fn === "function" ? fn : null;
  }

  maybePrintPerfSummary() {
    const total = Math.max(this.pipelineSamples.length, this.transcribeSamples.length);
    if (!total || total % this.summaryEvery !== 0) return;

    if (this.pipelineSamples.length) {
      const p50 = Math.round(this.percentile(this.pipelineSamples, 50));
      const p95 = Math.round(this.percentile(this.pipelineSamples, 95));
      this.logger.log(
        `[PERF] summary pipeline n=${this.pipelineSamples.length} p50=${p50}ms p95=${p95}ms`
      );
    }

    if (this.transcribeSamples.length) {
      const p50 = Math.round(this.percentile(this.transcribeSamples, 50));
      const p95 = Math.round(this.percentile(this.transcribeSamples, 95));
      this.logger.log(
        `[PERF] summary transcribe n=${this.transcribeSamples.length} p50=${p50}ms p95=${p95}ms`
      );
    }

    if (this.preprocessSamples.length) {
      const p50 = Math.round(this.percentile(this.preprocessSamples, 50));
      const p95 = Math.round(this.percentile(this.preprocessSamples, 95));
      this.logger.log(
        `[PERF] summary preprocess n=${this.preprocessSamples.length} p50=${p50}ms p95=${p95}ms`
      );
    }

    if (this.pasteSamples.length) {
      const p50 = Math.round(this.percentile(this.pasteSamples, 50));
      const p95 = Math.round(this.percentile(this.pasteSamples, 95));
      this.logger.log(
        `[PERF] summary paste n=${this.pasteSamples.length} p50=${p50}ms p95=${p95}ms`
      );
    }
  }
}

module.exports = {
  DiagnosticsService,
};
