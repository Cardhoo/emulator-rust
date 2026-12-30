use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use thiserror::Error;
use tracing::{info, warn};

use crate::control::AudioControl;
use crate::ring::{AudioRingBuffer, PcmFormat};

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("audio protocol error: {0}")]
    Protocol(String),

    #[error("no default audio output device available")]
    NoOutputDevice,

    #[error("audio device error: {0}")]
    Device(String),
}

pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| d.description().ok().map(|desc| desc.name().to_owned()))
        .collect()
}

pub struct AudioOutput {
    _stream: Stream,
    pub format: PcmFormat,
    pub device_name: String,
}

impl AudioOutput {
    pub fn open_default(
        ring: AudioRingBuffer,
        control: AudioControl,
    ) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;
        let device_name = device
            .description()
            .map(|desc| desc.name().to_owned())
            .unwrap_or_else(|_| "default".to_owned());

        let supported = device
            .default_output_config()
            .map_err(|e| AudioError::Device(e.to_string()))?;
        let sample_format = supported.sample_format();
        let stream_cfg: StreamConfig = supported.into();
        let format = PcmFormat {
            sample_rate: stream_cfg.sample_rate,
            channels: stream_cfg.channels,
        };

        let err_fn = |err| {
            warn!(error = %err, "audio output stream error");
        };

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                &stream_cfg,
                move |data: &mut [f32], _| {
                    ring.try_pop_into(data, control.gain());
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => {
                let mut scratch = Vec::new();
                device.build_output_stream(
                    &stream_cfg,
                    move |data: &mut [i16], _| {
                        if scratch.len() != data.len() {
                            scratch.resize(data.len(), 0.0_f32);
                        }
                        ring.try_pop_into(&mut scratch, control.gain());
                        for (dst, &src) in data.iter_mut().zip(&scratch) {
                            *dst = (src * i16::MAX as f32) as i16;
                        }
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::U16 => {
                let mut scratch = Vec::new();
                device.build_output_stream(
                    &stream_cfg,
                    move |data: &mut [u16], _| {
                        if scratch.len() != data.len() {
                            scratch.resize(data.len(), 0.0_f32);
                        }
                        ring.try_pop_into(&mut scratch, control.gain());
                        for (dst, &src) in data.iter_mut().zip(&scratch) {
                            *dst = ((src * 0.5 + 0.5) * u16::MAX as f32) as u16;
                        }
                    },
                    err_fn,
                    None,
                )
            }
            other => {
                return Err(AudioError::Device(format!(
                    "unsupported sample format: {other:?}"
                )));
            }
        }
        .map_err(|e| AudioError::Device(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioError::Device(e.to_string()))?;

        info!(
            device = %device_name,
            sample_rate = format.sample_rate,
            channels = format.channels,
            "audio output initialized"
        );

        Ok(Self {
            _stream: stream,
            format,
            device_name,
        })
    }
}
