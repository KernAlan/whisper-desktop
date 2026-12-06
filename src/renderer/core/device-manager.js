import { isBluetoothLabel } from "./audio-engine.js";

const PREFERRED_DEVICE_STORAGE_KEY = "preferredAudioInputDeviceId";
const preferredKeywords = ["microphone", "mic", "usb", "array", "webcam", "camera"];
const avoidKeywords = ["stereo mix", "virtual", "cable output", "monitor"];

function isBareDefaultLabel(device) {
  const id = (device?.deviceId || "").toLowerCase();
  if (id !== "default" && id !== "communications") return false;
  const label = (device?.label || "").trim().toLowerCase();
  return !label || label === "default" || label === "communications";
}

// Prefer any wired, USB or built-in mic over a Bluetooth headset mic. Using the
// headset mic forces the headphones out of stereo, so it is the last resort.
function scoreAudioDevice(device) {
  const label = (device.label || "").toLowerCase();
  let score = 0;

  // A bare "Default" with no name says nothing about the real device.
  if (isBareDefaultLabel(device)) score -= 100;
  if (device.deviceId === "default") score += 10;
  if (preferredKeywords.some((keyword) => label.includes(keyword))) score += 25;
  if (isBluetoothLabel(label)) score -= 60;
  if (avoidKeywords.some((keyword) => label.includes(keyword))) score -= 40;

  return score;
}

function getPreferredDeviceId() {
  try {
    return localStorage.getItem(PREFERRED_DEVICE_STORAGE_KEY);
  } catch (_error) {
    return null;
  }
}

function setPreferredDeviceId(deviceId) {
  try {
    localStorage.setItem(PREFERRED_DEVICE_STORAGE_KEY, deviceId);
  } catch (_error) {
    // Ignore storage failures.
  }
}

function isUsableNonBluetooth(device) {
  const label = (device?.label || "").toLowerCase();
  return (
    !isBareDefaultLabel(device) &&
    !isBluetoothLabel(label) &&
    !avoidKeywords.some((keyword) => label.includes(keyword))
  );
}

export async function chooseBestAudioInputDevice() {
  const devices = await navigator.mediaDevices.enumerateDevices();
  const audioInputDevices = devices.filter((device) => device.kind === "audioinput");
  if (!audioInputDevices.length) return null;

  const preferredDeviceId = getPreferredDeviceId();
  if (preferredDeviceId) {
    const preferredDevice = audioInputDevices.find(
      (device) => device.deviceId === preferredDeviceId
    );
    // The stored id is written automatically, not picked by hand, so a
    // Bluetooth headset mic must not stick once a better mic is plugged in.
    if (
      preferredDevice &&
      !isBareDefaultLabel(preferredDevice) &&
      !(isBluetoothLabel(preferredDevice.label) && audioInputDevices.some(isUsableNonBluetooth))
    ) {
      return preferredDevice;
    }
  }

  return audioInputDevices
    .slice()
    .sort((a, b) => scoreAudioDevice(b) - scoreAudioDevice(a))[0];
}

export async function listAudioDevices() {
  const devices = await navigator.mediaDevices.enumerateDevices();
  return devices.filter((device) => device.kind === "audioinput");
}

export {
  getPreferredDeviceId,
  setPreferredDeviceId,
};
