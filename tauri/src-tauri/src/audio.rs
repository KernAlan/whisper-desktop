//! Microphone capture to 16 kHz mono WAV. The stream lives on its own thread
//! because cpal streams cannot move between threads.

use crate::log::log;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{mpsc, Arc, Mutex};

const RATE: u32 = 16_000;
/// A forgotten recording stops growing here (about 230 MB at 48 kHz).
const MAX_MINUTES: usize = 20;

pub const BARS: usize = 31;

pub struct Recording {
    /// The live samples and their rate, for the level display.
    live: (Samples, u32),
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<Vec<u8>>,
}

impl Recording {
    /// Returns once the microphone is actually capturing.
    pub fn start() -> Result<Self, String> {
        let (stop, stopped) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let (ready, opened) = mpsc::channel();
        std::thread::spawn(move || match open() {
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
        Ok(Self { live, stop, done })
    }

    /// A meter that reads the newest audio until the recording is finished.
    pub fn meter(&self) -> impl Fn() -> Option<[f32; BARS]> + Send + 'static {
        let samples = Arc::downgrade(&self.live.0);
        let window = (self.live.1 as usize / 20).max(BARS);
        move || {
            let samples = samples.upgrade()?;
            let samples = samples.lock().unwrap();
            let tail = &samples[samples.len().saturating_sub(window)..];
            let mut peaks = [0.0; BARS];
            for (peak, slice) in peaks.iter_mut().zip(tail.chunks((tail.len() / BARS).max(1))) {
                *peak = slice.iter().fold(0.0f32, |max, s| max.max(s.abs()));
            }
            Some(peaks)
        }
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        self.stop.send(()).map_err(|e| e.to_string())?;
        self.done.recv().map_err(|e| e.to_string())
    }
}

type Samples = Arc<Mutex<Vec<f32>>>;

fn open() -> Result<(cpal::Stream, Samples, u32), String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No microphone found")?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let samples: Samples = Default::default();
    let most = rate as usize * 60 * MAX_MINUTES;
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build(&device, &config.into(), channels, samples.clone(), most, |s: f32| s),
        cpal::SampleFormat::I16 => build(&device, &config.into(), channels, samples.clone(), most, |s: i16| {
            s as f32 / 32768.0
        }),
        cpal::SampleFormat::I32 => build(&device, &config.into(), channels, samples.clone(), most, |s: i32| {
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
            |error| log!("microphone error: {error}"),
            None,
        )
        .map_err(|e| e.to_string())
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
    fn long_audio_is_split_without_losing_samples() {
        let wav = super::wav(&vec![1; 16_000 * 700]);
        let pieces = super::split(&wav);
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces.iter().map(|p| p.len() - 44).sum::<usize>(), wav.len() - 44);
    }
}
