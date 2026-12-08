//! Microphone capture and conversion to the 16 kHz mono f32 that whisper wants.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

pub const WHISPER_RATE: u32 = 16_000;

/// One recording in progress. Dropping it stops the microphone.
pub struct Recording {
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

impl Recording {
    pub fn start() -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| anyhow!("no microphone found"))?;
        let config = device
            .default_input_config()
            .context("reading the microphone's default config")?;
        let rate = config.sample_rate();
        let channels = config.channels() as usize;
        let samples = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 30)));

        let stream = match config.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config.into(), channels, &samples)?,
            SampleFormat::I16 => build::<i16>(&device, config.into(), channels, &samples)?,
            SampleFormat::I32 => build::<i32>(&device, config.into(), channels, &samples)?,
            SampleFormat::U16 => build::<u16>(&device, config.into(), channels, &samples)?,
            other => return Err(anyhow!("unsupported microphone sample format {other}")),
        };
        stream.play().context("starting the microphone")?;
        Ok(Self {
            stream,
            samples,
            rate,
        })
    }

    /// Stops recording and returns 16 kHz mono samples.
    pub fn finish(self) -> Vec<f32> {
        let _ = self.stream.pause();
        drop(self.stream);
        let raw = std::mem::take(&mut *self.samples.lock().unwrap());
        resample(&raw, self.rate, WHISPER_RATE)
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    samples: &Arc<Mutex<Vec<f32>>>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let samples = samples.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mut out = samples.lock().unwrap();
            // Downmix each frame to mono.
            for frame in data.chunks(channels) {
                let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                out.push(sum / channels as f32);
            }
        },
        |err| eprintln!("microphone error: {err}"),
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
