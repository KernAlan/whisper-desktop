const test = require("node:test");
const assert = require("node:assert");
const os = require("node:os");
const { extractOpusPackets } = require("../src/main/services/openrouter-transcription");
const { TranscriptionService } = require("../src/main/services/transcription-service");

const quiet = { log() {}, warn() {}, error() {} };
const service = (extra) => new TranscriptionService({
  apiKey: "groq-key",
  openRouterApiKey: "or-key",
  model: "microsoft/mai-transcribe-2.5",
  fallbackModel: "whisper-large-v3-turbo",
  timeoutMs: 5000,
  maxQueue: 2,
  recoveryDir: os.tmpdir(),
  logger: quiet,
  ...extra,
});

function failingExcept(target, working) {
  const tried = [];
  target._createTranscription = async (_source, model) => {
    tried.push(model);
    if (model !== working) throw new Error("boom");
    return "hello";
  };
  return tried;
}

test("a failed primary falls back through both Groq models", async () => {
  const target = service();
  const tried = failingExcept(target, "nothing");
  target._createTranscription = async (_source, model) => {
    tried.push(model);
    if (model === "whisper-large-v3") return "hello";
    throw new Error("429 Rate limit reached");
  };
  const result = await target._transcribeOne(Buffer.alloc(1));
  assert.deepStrictEqual(result, { text: "hello", model: "whisper-large-v3" });
  assert.deepStrictEqual(tried, [
    "microsoft/mai-transcribe-2.5", "whisper-large-v3-turbo", "whisper-large-v3",
  ]);
});

test("without an OpenRouter key, Groq is used directly", async () => {
  const target = service({ openRouterApiKey: "" });
  const tried = failingExcept(target, "whisper-large-v3-turbo");
  await target._transcribeOne(Buffer.alloc(1));
  assert.deepStrictEqual(tried, ["whisper-large-v3-turbo"]);
});

test("a preview never spends a fallback request", async () => {
  const target = service();
  const tried = failingExcept(target, "whisper-large-v3-turbo");
  await assert.rejects(target._transcribeOne(Buffer.alloc(1), { preview: true }));
  assert.deepStrictEqual(tried, ["microsoft/mai-transcribe-2.5"]);
});

test("WebM packets are read through unknown-size containers and truncation", () => {
  const block = [0xa3, 0x86, 0x81, 0x00, 0x00, 0x80, 0x11, 0x22];
  const cluster = [0x1f, 0x43, 0xb6, 0x75, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
  const webm = Buffer.from([...cluster, ...block, ...block.slice(0, 5)]);
  assert.deepStrictEqual(extractOpusPackets(webm).map((p) => [...p]), [[0x11, 0x22]]);
});
