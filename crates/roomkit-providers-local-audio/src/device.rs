//! Select a device and negotiate mono-compatible PCM without changing the system default.
use super::AudioDevice;
use cpal::{
    BufferSize, Device, SampleFormat, StreamConfig, SupportedBufferSize,
    SupportedStreamConfigRange,
    traits::{DeviceTrait, HostTrait},
};
use roomkit::ChannelError;

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
pub(super) enum Pcm {
    I16,
    F32,
    U16,
    I32,
    F64,
}
impl Pcm {
    fn for_format(format: SampleFormat) -> Option<Self> {
        [
            (SampleFormat::I16, Self::I16),
            (SampleFormat::F32, Self::F32),
            (SampleFormat::U16, Self::U16),
            (SampleFormat::I32, Self::I32),
            (SampleFormat::F64, Self::F64),
        ]
        .into_iter()
        .find_map(|(known, pcm)| (known == format).then_some(pcm))
    }
}

pub(super) struct DeviceConfig {
    pub(super) device: Device,
    pub(super) config: StreamConfig,
    pub(super) format: Pcm,
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Input,
    Output,
}

impl Direction {
    pub(super) fn configure(
        self,
        selector: Option<&AudioDevice>,
        rate: u32,
        block_ms: u32,
        min_channels: u16,
    ) -> Result<DeviceConfig, ChannelError> {
        let device = self.device(selector)?;
        let ranges = match self {
            Self::Input => device.supported_input_configs()?.collect::<Vec<_>>(),
            Self::Output => device.supported_output_configs()?.collect(),
        };
        let (config, format) = negotiate(ranges, rate, block_ms, min_channels)
            .ok_or("audio device has no supported PCM configuration")?;
        Ok(DeviceConfig {
            device,
            config,
            format,
        })
    }
    /// Keep the rate the device runs at where every application shares it.
    ///
    /// On macOS, opening a microphone at another rate changes it for the whole
    /// system, and the streams other applications hold on it go silent.
    pub(super) fn configure_shared(
        self,
        selector: Option<&AudioDevice>,
        rate: u32,
        block_ms: u32,
        min_channels: u16,
    ) -> Result<DeviceConfig, ChannelError> {
        let preferred = self.configure(selector, rate, block_ms, min_channels)?;
        if cfg!(not(target_os = "macos")) {
            return Ok(preferred);
        }
        let current = match self {
            Self::Input => preferred.device.default_input_config(),
            Self::Output => preferred.device.default_output_config(),
        };
        match current {
            Ok(current) if current.sample_rate() != preferred.config.sample_rate => {
                self.configure(selector, current.sample_rate(), block_ms, min_channels)
            }
            _ => Ok(preferred),
        }
    }
    pub(super) fn use_default(self, device: &mut DeviceConfig) -> bool {
        let default = match self {
            Self::Input => device.device.default_input_config(),
            Self::Output => device.device.default_output_config(),
        };
        let Ok(default) = default else {
            return false;
        };
        let Some(format) = Pcm::for_format(default.sample_format()) else {
            return false;
        };
        let config = default.config();
        if !(1..=192_000).contains(&config.sample_rate)
            || config.channels == 0
            || (device.config == config && device.format == format)
        {
            return false;
        }
        device.config = config;
        device.format = format;
        true
    }
    fn device(self, selector: Option<&AudioDevice>) -> Result<Device, ChannelError> {
        let host = cpal::default_host();
        let Some(selector) = selector else {
            return match self {
                Self::Input => host
                    .default_input_device()
                    .ok_or_else(|| "no default microphone".into()),
                Self::Output => host
                    .default_output_device()
                    .ok_or_else(|| "no default speaker".into()),
            };
        };
        let devices = match self {
            Self::Input => host.input_devices()?.collect::<Vec<_>>(),
            Self::Output => host.output_devices()?.collect(),
        };
        let device = match selector {
            AudioDevice::Index(i) => devices.into_iter().nth(*i),
            AudioDevice::Name(name) => devices.into_iter().find(|device| {
                device.description().is_ok_and(|d| d.name() == name)
                    || device.id().is_ok_and(|id| id.to_string() == *name)
            }),
        };
        device.ok_or_else(|| format!("audio device {selector:?} was not found").into())
    }
}
fn negotiate(
    configs: Vec<SupportedStreamConfigRange>,
    rate: u32,
    block_ms: u32,
    min_channels: u16,
) -> Option<(StreamConfig, Pcm)> {
    let mut best = None;
    for range in configs {
        let Some(format) = Pcm::for_format(range.sample_format()) else {
            continue;
        };
        let min_rate = range.min_sample_rate().max(1);
        let max_rate = range.max_sample_rate().min(192_000);
        if min_rate > max_rate || range.channels() < min_channels {
            continue;
        }
        let actual = rate.clamp(min_rate, max_rate);
        let rank = (actual.abs_diff(rate), range.channels(), format);
        if best.as_ref().is_some_and(|(prior, _, _)| *prior <= rank) {
            continue;
        }
        let block = u32::try_from((u64::from(actual) * u64::from(block_ms) / 1000).max(1))
            .unwrap_or(u32::MAX);
        let mut config = range.with_sample_rate(actual).config();
        if let SupportedBufferSize::Range { min, max } = range.buffer_size() {
            config.buffer_size = BufferSize::Fixed(block.clamp(*min, *max));
        }
        best = Some((rank, config, format));
    }
    best.map(|(_, config, format)| (config, format))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chooses_a_supported_rate_and_block_size_for_each_device() {
        let make = |rate, channels, format| {
            SupportedStreamConfigRange::new(
                channels,
                rate,
                rate,
                SupportedBufferSize::Range { min: 64, max: 512 },
                format,
            )
        };
        let configs = vec![
            make(24_000, 1, SampleFormat::DsdU8),
            make(48_000, 2, SampleFormat::I16),
            make(44_100, 1, SampleFormat::F32),
        ];
        let (config, format) = negotiate(configs, 24_000, 20, 1).unwrap();
        assert_eq!((config.sample_rate, config.channels), (44_100, 1));
        assert!(matches!(format, Pcm::F32));
        assert!(matches!(config.buffer_size, BufferSize::Fixed(512)));
    }
}
