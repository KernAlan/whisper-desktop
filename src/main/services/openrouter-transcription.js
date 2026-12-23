// Transcription through OpenRouter (Microsoft MAI-Transcribe). The model rejects
// the WebM/Opus that MediaRecorder produces, so the audio is decoded to 16 kHz
// mono WAV here first.

const ENDPOINT = "https://openrouter.ai/api/v1/audio/transcriptions";
const SAMPLE_RATE = 16000;

// EBML elements we step into rather than over. Chrome writes Segment and
// Cluster with unknown sizes, so only their headers are consumed.
const CONTAINERS = new Set([0x18538067, 0x1f43b675, 0xa0]);
const BLOCKS = new Set([0xa3, 0xa1]); // SimpleBlock, Block

function readVint(buffer, offset, keepMarker) {
  const first = buffer[offset];
  if (!first) return null;
  const length = Math.clz32(first) - 23;
  if (offset + length > buffer.length) return null;
  let value = keepMarker ? first : first & (0xff >> length);
  for (let i = 1; i < length; i += 1) value = value * 256 + buffer[offset + i];
  return { value, length };
}

// Returns the Opus packets of a MediaRecorder WebM file. A truncated file (a
// live preview snapshot) yields every complete packet.
function extractOpusPackets(webm) {
  const packets = [];
  let offset = 0;
  while (offset < webm.length) {
    const id = readVint(webm, offset, true);
    if (!id) break;
    const size = readVint(webm, offset + id.length, false);
    if (!size) break;
    offset += id.length + size.length;
    if (CONTAINERS.has(id.value)) continue;
    if (offset + size.value > webm.length) break;
    if (BLOCKS.has(id.value)) {
      const track = readVint(webm, offset, false);
      // Block header: track number, 2-byte timecode, 1 flags byte. No lacing.
      const header = track ? track.length + 3 : 0;
      if (track && size.value > header && !(webm[offset + header - 1] & 0x06)) {
        packets.push(webm.subarray(offset + header, offset + size.value));
      }
    }
    offset += size.value;
  }
  return packets;
}

function encodeWav(left, right, samples) {
  const wav = Buffer.alloc(44 + samples * 2);
  wav.write("RIFF", 0);
  wav.writeUInt32LE(36 + samples * 2, 4);
  wav.write("WAVEfmt ", 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20); // PCM
  wav.writeUInt16LE(1, 22); // mono
  wav.writeUInt32LE(SAMPLE_RATE, 24);
  wav.writeUInt32LE(SAMPLE_RATE * 2, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write("data", 36);
  wav.writeUInt32LE(samples * 2, 40);
  for (let i = 0; i < samples; i += 1) {
    const value = Math.max(-1, Math.min(1, (left[i] + right[i]) / 2));
    wav.writeInt16LE(Math.round(value * 32767), 44 + i * 2);
  }
  return wav;
}

async function webmToWav(webm) {
  const packets = extractOpusPackets(webm);
  if (!packets.length) throw new Error("No Opus audio found in the recording.");
  const { OpusDecoder } = await import("opus-decoder");
  const decoder = new OpusDecoder({ sampleRate: SAMPLE_RATE });
  await decoder.ready;
  try {
    const { channelData, samplesDecoded } = decoder.decodeFrames(packets);
    return encodeWav(channelData[0], channelData[1], samplesDecoded);
  } finally {
    decoder.free();
  }
}

async function transcribeWithOpenRouter({ apiKey, model, webm, signal }) {
  const wav = await webmToWav(webm);
  const response = await fetch(ENDPOINT, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${apiKey}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      model,
      input_audio: { data: wav.toString("base64"), format: "wav" },
    }),
    signal,
  });
  if (!response.ok) {
    const detail = (await response.text().catch(() => "")).slice(0, 300);
    throw new Error(`OpenRouter ${response.status} ${detail}`);
  }
  const body = await response.json();
  if (typeof body?.text !== "string") throw new Error("OpenRouter returned no transcript.");
  return body.text.trim();
}

module.exports = {
  extractOpusPackets,
  webmToWav,
  transcribeWithOpenRouter,
};
