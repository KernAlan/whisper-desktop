//! Microphone capture to 16 kHz mono WAV. The stream lives on its own thread
//! because cpal streams cannot move between threads.

use crate::log::log;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: u32 = 16_000;
/// A forgotten recording stops growing here (about 230 MB at 48 kHz).
const MAX_MINUTES: usize = 20;

pub const BARS: usize = 31;

/// Peaks below this are a muted or wrong microphone, not speech.
const SILENCE: f32 = 0.008;

pub struct Level {
    pub peaks: [f32; BARS],
    /// Something the person should know while still talking.
    pub warning: &'static str,
    /// The recording cannot go on and should be delivered now.
    pub ended: Option<&'static str>,
}

pub struct Recording {
    /// The live samples and their rate, for the level display.
    live: (Samples, u32),
    /// Set when the device reports that it failed.
    broken: Arc<AtomicBool>,
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<Vec<u8>>,
}

impl Recording {
    /// Returns once the microphone is actually capturing.
    pub fn start(microphone: Option<String>) -> Result<Self, String> {
        let (stop, stopped) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let (ready, opened) = mpsc::channel();
        let broken = Arc::new(AtomicBool::new(false));
        let report = broken.clone();
        std::thread::spawn(move || match open(microphone.as_deref(), report) {
            Ok((stream, samples, rate)) => {
                let _ = ready.send(Ok((samples.clone(), rate)));
                let _ = stopped.recv();
                drop(stream); // releases the mic as soon as recording stops
                let samples = samples.lock().unwrap();
                let _ = finished.send(wav(&resample(&samples, rate)));
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        });
        let live = opened.recv().map_err(|e| e.to_string())??;
        Ok(Self { live, broken, stop, done })
    }

    /// Reads the newest audio until the recording is finished.
    pub fn meter(&self) -> impl FnMut() -> Option<Level> + Send + 'static {
        let samples = Arc::downgrade(&self.live.0);
        let broken = self.broken.clone();
        let rate = self.live.1 as usize;
        let window = (rate / 20).max(BARS);
        let (mut heard, mut length, mut grew, began) = (false, 0, Instant::now(), Instant::now());
        move || {
            let samples = samples.upgrade()?;
            let samples = samples.lock().unwrap();
            let tail = &samples[samples.len().saturating_sub(window)..];
            let mut peaks = [0.0; BARS];
            for (peak, slice) in peaks.iter_mut().zip(tail.chunks((tail.len() / BARS).max(1))) {
                *peak = slice.iter().fold(0.0f32, |max, s| max.max(s.abs()));
            }
            heard |= peaks.iter().any(|&peak| peak >= SILENCE);
            if samples.len() != length {
                (length, grew) = (samples.len(), Instant::now());
            }
            let most = rate * 60 * MAX_MINUTES;
            let ended = if length >= most {
                Some("reached the 20 minute limit")
            } else if broken.load(Ordering::Relaxed) || grew.elapsed() > Duration::from_secs(2) {
                Some("the microphone stopped")
            } else {
                None
            };
            let warning = if !heard && began.elapsed() > Duration::from_secs(3) {
                "No sound from the mic"
            } else if most - length.min(most) < rate * 60 {
                "Under a minute left"
            } else {
                ""
            };
            Some(Level { peaks, warning, ended })
        }
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        self.stop.send(()).map_err(|e| e.to_string())?;
        self.done.recv().map_err(|e| e.to_string())
    }
}

type Samples = Arc<Mutex<Vec<f32>>>;

/// The chosen microphone if it is plugged in, else the system's.
fn open(microphone: Option<&str>, broken: Arc<AtomicBool>) -> Result<(cpal::Stream, Samples, u32), String> {
    let host = cpal::default_host();
    let chosen = microphone.and_then(|wanted| {
        host.input_devices().ok()?.find(|d| d.name().is_ok_and(|name| name == wanted))
    });
    if microphone.is_some() && chosen.is_none() {
        log!("chosen microphone is missing; using the default");
    }
    let device = chosen.or_else(|| host.default_input_device()).ok_or("No microphone found")?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let samples: Samples = Default::default();
    let most = rate as usize * 60 * MAX_MINUTES;
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build(&device, &config.into(), channels, samples.clone(), most, broken, |s: f32| s),
        cpal::SampleFormat::I16 => build(&device, &config.into(), channels, samples.clone(), most, broken, |s: i16| {
            s as f32 / 32768.0
        }),
        cpal::SampleFormat::I32 => build(&device, &config.into(), channels, samples.clone(), most, broken, |s: i32| {
            s as f32 / 2_147_483_648.0
        }),
        other => return Err(format!("Unsupported microphone format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, samples, rate))
}

fn build<T: cpal::SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    samples: Samples,
    most: usize,
    broken: Arc<AtomicBool>,
    to_f32: fn(T) -> f32,
) -> Result<cpal::Stream, String> {
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let mut out = samples.lock().unwrap();
                for frame in data.chunks(channels).take(most.saturating_sub(out.len())) {
                    out.push(frame.iter().map(|&s| to_f32(s)).sum::<f32>() / frame.len() as f32);
                }
            },
            move |error| {
                log!("microphone error: {error}");
                broken.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| e.to_string())
}

pub fn microphones() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .into_iter()
        .flatten()
        .filter_map(|device| device.name().ok())
        .collect()
}

pub fn is_silent(wav_file: &[u8]) -> bool {
    let most = (SILENCE * 32767.0) as u16;
    wav_file.get(44..).unwrap_or_default().chunks_exact(2).all(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() < most)
}

/// Averages each output sample's window, which is enough filtering for speech.
pub fn resample(input: &[f32], rate: u32) -> Vec<i16> {
    let step = rate as f64 / RATE as f64;
    let length = (input.len() as f64 / step) as usize;
    (0..length)
        .map(|i| {
            let start = (i as f64 * step) as usize;
            let end = (((i + 1) as f64 * step) as usize).clamp(start + 1, input.len());
            let mean = input[start..end].iter().sum::<f32>() / (end - start) as f32;
            (mean.clamp(-1.0, 1.0) * 32767.0) as i16
        })
        .collect()
}

/// Splits a long WAV into pieces of at most five minutes, cutting at the quietest
/// moment of each last 30 seconds so words stay whole.
pub fn split(wav_file: &[u8]) -> Vec<Vec<u8>> {
    const PIECE: usize = 300 * RATE as usize;
    const SEARCH: usize = 30 * RATE as usize;
    const WINDOW: usize = RATE as usize / 5;
    if wav_file.len() <= 44 + PIECE * 2 {
        return vec![wav_file.to_vec()];
    }
    let samples: Vec<i16> = wav_file[44..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let mut pieces = Vec::new();
    let mut start = 0;
    while samples.len() - start > PIECE {
        let cut = (start + PIECE - SEARCH..start + PIECE - WINDOW)
            .step_by(WINDOW)
            .min_by_key(|&i| samples[i..i + WINDOW].iter().map(|s| s.unsigned_abs() as u64).sum::<u64>())
            .unwrap_or(start + PIECE - WINDOW)
            + WINDOW / 2;
        pieces.push(wav(&samples[start..cut]));
        start = cut;
    }
    pieces.push(wav(&samples[start..]));
    pieces
}

pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    for sample in samples {
        out.extend(sample.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_second_at_48k_becomes_one_second_of_16k_wav() {
        let wav = super::wav(&super::resample(&vec![0.5; 48_000], 48_000));
        assert_eq!(wav.len(), 44 + 32_000);
        assert_eq!(&wav[0..4], b"RIFF");
    }

    #[test]
    fn a_muted_microphone_is_silent_and_quiet_speech_is_not() {
        assert!(super::is_silent(&super::wav(&vec![20; 16_000])));
        assert!(!super::is_silent(&super::wav(&vec![2_000; 16_000])));
    }

    #[test]
    fn long_audio_is_split_without_losing_samples() {
        let wav = super::wav(&vec![1; 16_000 * 700]);
        let pieces = super::split(&wav);
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces.iter().map(|p| p.len() - 44).sum::<usize>(), wav.len() - 44);
    }
}
