//! TEN-VAD settings and conversion to the native Sherpa configuration.
use roomkit::{ChannelError, voice::pipeline::VadConfig};
use serde::{Deserialize, Serialize};
use sherpa_onnx::{TenVadModelConfig, VadModelConfig};

/// Local 16 kHz TEN-VAD settings, with the same defaults as RoomKit Python.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SherpaOnnxVadConfig {
    /// Minimum native speech probability.
    pub threshold: f32,
    /// Consecutive silence needed to close a turn.
    pub silence_threshold_ms: u32,
    /// Minimum accepted segment duration after onset, including trailing silence.
    pub min_speech_duration_ms: u32,
    /// PCM retained through onset so recognition also hears the first syllable.
    pub speech_pad_ms: u32,
    /// Maximum open utterance in seconds.
    pub max_speech_duration: f32,
    /// End on sustained quiet below this PCM16 RMS. Zero disables the shortcut.
    pub energy_silence_rms: f64,
}

impl Default for SherpaOnnxVadConfig {
    fn default() -> Self {
        Self {
            threshold: 0.35,
            silence_threshold_ms: 500,
            min_speech_duration_ms: 250,
            speech_pad_ms: 1000,
            max_speech_duration: 20.0,
            energy_silence_rms: 20.0,
        }
    }
}

impl SherpaOnnxVadConfig {
    pub(super) fn validate(&self) -> Result<(), ChannelError> {
        if !(0.01..1.0).contains(&f64::from(self.threshold)) {
            return Err("TEN-VAD threshold must be at least 0.01 and below 1".into());
        }
        if !self.max_speech_duration.is_finite()
            || self.max_speech_duration <= 0.0
            || f64::from(self.max_speech_duration) * 16_000.0 > f64::from(i32::MAX)
            || !self.energy_silence_rms.is_finite()
            || self.energy_silence_rms < 0.0
            || self.silence_threshold_ms == 0
        {
            return Err("invalid TEN-VAD duration or silence threshold".into());
        }
        Ok(())
    }

    pub(super) fn configured(&self, config: &VadConfig) -> Result<Self, ChannelError> {
        let overrides = config.settings(
            "SherpaOnnxVAD",
            &[
                "threshold",
                "silence_threshold_ms",
                "min_speech_duration_ms",
                "speech_pad_ms",
                "max_speech_duration",
                "energy_silence_rms",
            ],
        )?;
        let mut fields = serde_json::to_value(self)?;
        fields
            .as_object_mut()
            .ok_or("invalid TEN-VAD settings")?
            .extend(overrides);
        let next: Self = serde_json::from_value(fields)?;
        next.validate()?;
        Ok(next)
    }

    pub(super) fn native(&self, model: &str) -> VadModelConfig {
        VadModelConfig {
            ten_vad: TenVadModelConfig {
                model: Some(model.into()),
                threshold: self.threshold,
                window_size: 256,
                min_silence_duration: 0.05,
                min_speech_duration: 0.1,
                max_speech_duration: self.max_speech_duration,
            },
            sample_rate: 16_000,
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_threshold_bounds_are_checked_before_opening_a_stream() {
        for (threshold, valid) in [
            (0.005, false),
            (0.01_f32, false),
            (0.01_f32.next_up(), true),
            (0.99, true),
            (1.0, false),
        ] {
            let config = SherpaOnnxVadConfig {
                threshold,
                ..Default::default()
            };
            assert_eq!(config.validate().is_ok(), valid);
        }
    }

    #[test]
    fn named_settings_override_extra_and_bad_settings_are_rejected() {
        let original = SherpaOnnxVadConfig::default();
        let mut overrides = VadConfig {
            speech_pad_ms: Some(800),
            ..Default::default()
        };
        overrides.extra.insert("threshold".into(), 0.55.into());
        overrides.extra.insert("speech_pad_ms".into(), 600.into());
        let updated = original.configured(&overrides).unwrap();
        assert_eq!(updated.speech_pad_ms, 800);
        assert!((updated.threshold - 0.55).abs() < f32::EPSILON);
        for (key, value) in [
            ("typo", 1.into()),
            ("threshold", 2.0.into()),
            ("energy_silence_rms", (-1.0).into()),
            ("max_speech_duration", false.into()),
        ] {
            let mut bad = VadConfig::default();
            bad.extra.insert(key.into(), value);
            assert!(original.configured(&bad).is_err());
        }
    }
}
