pub mod ducking;
pub mod resample;
pub mod vad;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, Stream, StreamConfig};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use thiserror::Error;

use crate::resample::MonoResampler;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("no audio input device found")]
    NoInputDevice,
    #[error("requested input device `{0}` not found")]
    DeviceNotFound(String),
    #[error("audio device configuration error: {0}")]
    Config(String),
    #[error("audio stream error: {0}")]
    Stream(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

pub fn list_input_devices() -> Vec<InputDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok());
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| {
            let name = d.name().ok()?;
            let is_default = default_name.as_deref() == Some(name.as_str());
            Some(InputDeviceInfo { name, is_default })
        })
        .collect()
}

pub struct CaptureSession {
    _stream: Stream,
    consumer: HeapCons<f32>,
    running: Arc<AtomicBool>,
}

impl CaptureSession {
    pub fn start(preferred_device: Option<&str>) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = match preferred_device.filter(|s| !s.trim().is_empty()) {
            Some(name) => host
                .input_devices()
                .map_err(|e| AudioError::Config(e.to_string()))?
                .find(|d| d.name().ok().as_deref() == Some(name))
                .ok_or_else(|| AudioError::DeviceNotFound(name.to_string()))?,
            None => host
                .default_input_device()
                .ok_or(AudioError::NoInputDevice)?,
        };

        let supported = device
            .default_input_config()
            .map_err(|e| AudioError::Config(e.to_string()))?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let channels = config.channels as usize;
        let sample_rate = config.sample_rate.0;

        let rb = HeapRb::<f32>::new(16_000 * 30);
        let (mut prod, cons) = rb.split();
        let running = Arc::new(AtomicBool::new(true));
        let running_cb = Arc::clone(&running);

        let err_fn = |err| {
            tracing::warn!(?err, "cpal input stream error");
        };

        let mut resampler = MonoResampler::new(sample_rate, channels);
        let mut scratch = Vec::with_capacity(2048);
        let mut out_16k = Vec::with_capacity(2048);

        let stream = match sample_format {
            SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _| {
                    if !running_cb.load(Ordering::Relaxed) {
                        return;
                    }
                    push_resampling(&mut resampler, data, &mut out_16k, &mut prod);
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _| {
                    if !running_cb.load(Ordering::Relaxed) {
                        return;
                    }
                    scratch.clear();
                    scratch.extend(data.iter().map(|&s| s.to_sample::<f32>()));
                    push_resampling(&mut resampler, &scratch, &mut out_16k, &mut prod);
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_input_stream(
                &config,
                move |data: &[u16], _| {
                    if !running_cb.load(Ordering::Relaxed) {
                        return;
                    }
                    scratch.clear();
                    scratch.extend(data.iter().map(|&s| s.to_sample::<f32>()));
                    push_resampling(&mut resampler, &scratch, &mut out_16k, &mut prod);
                },
                err_fn,
                None,
            ),
            other => {
                return Err(AudioError::Config(format!(
                    "unsupported input sample format: {other:?}"
                )));
            }
        }
        .map_err(|e| AudioError::Stream(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioError::Stream(e.to_string()))?;

        Ok(Self {
            _stream: stream,
            consumer: cons,
            running,
        })
    }

    pub fn drain_into(&mut self, dest: &mut Vec<f32>) -> usize {
        let mut count = 0;
        while let Some(s) = self.consumer.try_pop() {
            dest.push(s);
            count += 1;
        }
        count
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
    }
}

fn push_resampling(
    resampler: &mut MonoResampler,
    interleaved: &[f32],
    out_16k: &mut Vec<f32>,
    prod: &mut HeapProd<f32>,
) {
    out_16k.clear();
    resampler.push_interleaved(interleaved, out_16k);
    for &sample in out_16k.iter() {
        let _ = prod.try_push(sample);
    }
}
