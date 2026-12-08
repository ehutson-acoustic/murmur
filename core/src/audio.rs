//! Microphone capture and conversion to the 16 kHz mono f32 that whisper wants.

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

use crate::log;

pub const WHISPER_RATE: u32 = 16_000;

/// How often the live input level is reported while recording.
const LEVEL_INTERVAL: Duration = Duration::from_millis(50);

/// Names of the available microphones.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| d.description().ok().map(|desc| desc.name().to_string()))
        .collect()
}

fn find_device(name: &str) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if !name.is_empty() {
        if let Ok(mut devices) = host.input_devices()
            && let Some(d) = devices.find(|d| d.description().is_ok_and(|desc| desc.name() == name))
        {
            return Ok(d);
        }
        log!("microphone {name:?} not found; using the system default");
    }
    host.default_input_device()
        .ok_or_else(|| anyhow!("no microphone found"))
}

/// One recording in progress. The cpal stream lives on its own thread (it is not
/// `Send` on every platform); this handle stops it and collects the samples.
pub struct Recording {
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<Vec<f32>>,
    tap: Tap,
}

/// Read access to the samples a recording has captured so far, for the live preview.
/// Cheap to clone; usable from any thread while the recording runs.
#[derive(Clone)]
pub struct Tap {
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

impl Tap {
    /// A tap over a buffer filled by someone else (`murmur-cli simulate` feeds a WAV file).
    pub fn new(samples: Arc<Mutex<Vec<f32>>>, rate: u32) -> Self {
        Self { samples, rate }
    }

    /// The last `max_secs` of audio as 16 kHz mono, and the total seconds captured.
    /// Holds the capture lock only for a copy of the tail; resamples after releasing it.
    pub fn snapshot(&self, max_secs: f32) -> (Vec<f32>, f32) {
        let (tail, total) = {
            let samples = self.samples.lock().unwrap();
            let start = tail_start(samples.len(), self.rate, max_secs);
            (samples[start..].to_vec(), samples.len())
        };
        (
            resample(&tail, self.rate, WHISPER_RATE),
            total as f32 / self.rate as f32,
        )
    }
}

/// Index where the last `max_secs` of a buffer at `rate` begins.
fn tail_start(len: usize, rate: u32, max_secs: f32) -> usize {
    let keep = (max_secs.max(0.0) * rate as f32) as usize;
    len.saturating_sub(keep)
}

impl Recording {
    /// Starts the microphone. `on_level` gets the input level (RMS, 0..1) every 50 ms.
    pub fn start(device: &str, on_level: impl Fn(f32) + Send + 'static) -> Result<Self> {
        let device_name = device.to_string();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<Vec<f32>>();
        let samples = Arc::new(Mutex::new(Vec::new()));
        let shared = samples.clone();

        std::thread::Builder::new()
            .name("murmur-mic".into())
            .spawn(move || {
                let level = Arc::new(AtomicU32::new(0));
                let (stream, rate) = match open(&device_name, &samples, &level) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(rate));
                // Report the level until told to stop (or the handle is dropped).
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    stop_rx.recv_timeout(LEVEL_INTERVAL)
                {
                    on_level(f32::from_bits(level.load(Ordering::Relaxed)));
                }
                let _ = stream.pause();
                drop(stream);
                let raw = std::mem::take(&mut *samples.lock().unwrap());
                let _ = done_tx.send(resample(&raw, rate, WHISPER_RATE));
            })?;

        let rate = ready_rx
            .recv()
            .map_err(|_| anyhow!("microphone thread ended early"))??;
        Ok(Self {
            stop: stop_tx,
            done: done_rx,
            tap: Tap::new(shared, rate),
        })
    }

    /// A handle for reading the samples captured so far without stopping the recording.
    pub fn tap(&self) -> Tap {
        self.tap.clone()
    }

    /// Tells the microphone thread to stop. Returns at once; `finish` collects the samples.
    pub fn stop(&self) {
        let _ = self.stop.send(());
    }

    /// Stops recording and returns 16 kHz mono samples. Blocks while the
    /// microphone thread resamples, so keep it off the UI thread.
    pub fn finish(self) -> Vec<f32> {
        self.stop();
        self.done.recv().unwrap_or_default()
    }
}

fn open(
    device_name: &str,
    samples: &Arc<Mutex<Vec<f32>>>,
    level: &Arc<AtomicU32>,
) -> Result<(cpal::Stream, u32)> {
    let device = find_device(device_name)?;
    let config = device
        .default_input_config()
        .context("reading the microphone's default config")?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config.into(), channels, samples, level)?,
        SampleFormat::I16 => build::<i16>(&device, config.into(), channels, samples, level)?,
        SampleFormat::I32 => build::<i32>(&device, config.into(), channels, samples, level)?,
        SampleFormat::U16 => build::<u16>(&device, config.into(), channels, samples, level)?,
        other => return Err(anyhow!("unsupported microphone sample format {other}")),
    };
    stream.play().context("starting the microphone")?;
    Ok((stream, rate))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    samples: &Arc<Mutex<Vec<f32>>>,
    level: &Arc<AtomicU32>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let samples = samples.clone();
    let level = level.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mut out = samples.lock().unwrap();
            let start = out.len();
            // Downmix each frame to mono.
            for frame in data.chunks(channels) {
                let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                out.push(sum / channels as f32);
            }
            level.store(rms(&out[start..]).to_bits(), Ordering::Relaxed);
        },
        |err| log!("microphone error: {err}"),
        None,
    )?;
    Ok(stream)
}

/// Linear resampling with a box filter first when downsampling. Good enough for speech.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let filtered;
    let src = if from > to {
        let width = (from as f32 / to as f32).ceil() as usize;
        filtered = box_filter(input, width);
        &filtered[..]
    } else {
        input
    };
    let ratio = from as f64 / to as f64;
    let out_len = (src.len() as f64 / ratio).floor() as usize;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;
            let a = src[idx];
            let b = *src.get(idx + 1).unwrap_or(&a);
            a + (b - a) * frac
        })
        .collect()
}

fn box_filter(input: &[f32], width: usize) -> Vec<f32> {
    if width <= 1 {
        return input.to_vec();
    }
    let mut out = Vec::with_capacity(input.len());
    let mut acc = 0.0f32;
    for i in 0..input.len() {
        acc += input[i];
        if i >= width {
            acc -= input[i - width];
        }
        out.push(acc / width.min(i + 1) as f32);
    }
    out
}

/// Root-mean-square level, to skip recordings that are only silence.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Reads a WAV file and returns 16 kHz mono samples.
pub fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = reader.spec();
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()?
        }
    };
    let ch = spec.channels as usize;
    let mono: Vec<f32> = interleaved
        .chunks(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect();
    Ok(resample(&mono, spec.sample_rate, WHISPER_RATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Vec<f32> {
        (0..n).map(|i| i as f32 / n as f32).collect()
    }

    #[test]
    fn resample_same_rate_is_identity() {
        let x = ramp(100);
        assert_eq!(resample(&x, 16_000, 16_000), x);
    }

    #[test]
    fn resample_empty_is_empty() {
        assert!(resample(&[], 48_000, 16_000).is_empty());
        assert!(resample(&[], 8_000, 16_000).is_empty());
    }

    #[test]
    fn resample_downsample_length() {
        assert_eq!(resample(&ramp(48_000), 48_000, 16_000).len(), 16_000);
        // 44.1 kHz is not an integer multiple: length is floor(n * to / from).
        assert_eq!(resample(&ramp(44_100), 44_100, 16_000).len(), 16_000);
    }

    #[test]
    fn resample_upsample_length() {
        assert_eq!(resample(&ramp(8_000), 8_000, 16_000).len(), 16_000);
    }

    #[test]
    fn resample_keeps_a_constant_signal_constant() {
        let x = vec![0.5; 4_800];
        for (from, to) in [(48_000, 16_000), (8_000, 16_000)] {
            let y = resample(&x, from, to);
            // The box filter ramps in over the first samples; check the rest.
            assert!(y[4..y.len() - 1].iter().all(|v| (v - 0.5).abs() < 1e-5));
        }
    }

    #[test]
    fn tail_start_keeps_the_last_seconds() {
        assert_eq!(tail_start(48_000 * 20, 48_000, 8.0), 48_000 * 12);
        // Shorter than the window: everything.
        assert_eq!(tail_start(16_000, 48_000, 8.0), 0);
        assert_eq!(tail_start(0, 16_000, 8.0), 0);
        assert_eq!(tail_start(100, 16_000, -1.0), 100);
    }

    #[test]
    fn snapshot_returns_the_resampled_tail_and_total() {
        let buf = Arc::new(Mutex::new(vec![0.25f32; 48_000 * 3]));
        let tap = Tap::new(buf.clone(), 48_000);
        let (tail, total) = tap.snapshot(1.0);
        assert_eq!(tail.len(), 16_000);
        assert!((total - 3.0).abs() < 1e-6);
        // Capture carries on after a snapshot.
        buf.lock().unwrap().extend([0.0; 48_000]);
        assert!((tap.snapshot(10.0).1 - 4.0).abs() < 1e-6);
    }

    #[test]
    fn rms_values() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0.0; 10]), 0.0);
        assert!((rms(&[0.5; 10]) - 0.5).abs() < 1e-6);
        assert!((rms(&[0.5, -0.5, 0.5, -0.5]) - 0.5).abs() < 1e-6);
        assert!((rms(&[1.0, 0.0]) - 0.5f32.sqrt()).abs() < 1e-6);
    }
}
