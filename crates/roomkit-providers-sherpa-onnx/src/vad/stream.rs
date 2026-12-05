//! Native detector, speech pre-roll and turn boundaries for one microphone.
use super::SherpaOnnxVadConfig;
use roomkit::{
    ChannelError,
    voice::pipeline::{VadEvent, VadEventType},
};
use sherpa_onnx::VoiceActivityDetector;
use std::collections::VecDeque;

pub(super) struct Stream {
    detector: VoiceActivityDetector,
    config: SherpaOnnxVadConfig,
    pre_roll: VecDeque<u8>,
    speech: Option<Vec<u8>>,
    speech_ms: f64,
    silence_ms: f64,
    quiet_ms: f64,
}
impl Stream {
    pub(super) fn new(model: &str, config: &SherpaOnnxVadConfig) -> Result<Self, ChannelError> {
        let detector = VoiceActivityDetector::create(&config.native(model), 60.0)
            .ok_or("could not initialize the Sherpa-ONNX TEN-VAD detector")?;
        Ok(Self {
            detector,
            config: config.clone(),
            pre_roll: VecDeque::new(),
            speech: None,
            speech_ms: 0.0,
            silence_ms: 0.0,
            quiet_ms: 0.0,
        })
    }

    pub(super) fn process(&mut self, pcm: &[u8]) -> Result<Option<VadEvent>, ChannelError> {
        let count = f64::from(u32::try_from(pcm.len() / 2)?);
        let mut square_sum = 0.0;
        let mut window = [0.0_f32; 256];
        for block in pcm.chunks(2 * window.len()) {
            let samples = block.as_chunks::<2>().0;
            for (&raw, out) in samples.iter().zip(&mut window) {
                let value = i16::from_le_bytes(raw);
                square_sum += f64::from(value).powi(2);
                *out = f32::from(value) / 32768.0;
            }
            self.detector.accept_waveform(
                window
                    .get(..samples.len())
                    .ok_or("invalid TEN-VAD window")?,
            );
            while !self.detector.is_empty() {
                self.detector.pop();
            }
        }
        let detected = self.detector.detected();
        let ms = count / 16.0;
        let rms = (square_sum / count).sqrt();
        Ok(if self.speech.is_some() {
            self.advance(pcm, ms, detected, rms)
        } else {
            self.onset(pcm, ms, detected)
        })
    }

    fn onset(&mut self, pcm: &[u8], ms: f64, detected: bool) -> Option<VadEvent> {
        self.pre_roll.extend(pcm);
        // Always include the current frame, even when no pre-roll is requested.
        let keep = (self.config.speech_pad_ms as usize)
            .saturating_mul(32)
            .max(pcm.len());
        self.pre_roll
            .drain(..self.pre_roll.len().saturating_sub(keep));
        if !detected {
            return None;
        }
        let mut event = VadEvent::new(VadEventType::SpeechStart);
        let audio: Vec<_> = self.pre_roll.drain(..).collect();
        event.audio_bytes = Some(audio.clone().into());
        event.confidence = Some(1.0);
        self.speech = Some(audio);
        self.speech_ms = ms;
        self.silence_ms = 0.0;
        self.quiet_ms = 0.0;
        Some(event)
    }

    fn advance(&mut self, pcm: &[u8], ms: f64, detected: bool, rms: f64) -> Option<VadEvent> {
        self.speech.as_mut()?.extend_from_slice(pcm);
        self.speech_ms += ms;
        self.silence_ms = if detected { 0.0 } else { self.silence_ms + ms };
        self.quiet_ms = if rms < self.config.energy_silence_rms {
            self.quiet_ms + ms
        } else {
            0.0
        };
        let silence = f64::from(self.config.silence_threshold_ms);
        let forced = self.speech_ms >= f64::from(self.config.max_speech_duration) * 1000.0;
        if !forced && self.silence_ms < silence && self.quiet_ms < silence {
            return None;
        }
        if forced || self.quiet_ms >= silence && self.silence_ms < silence {
            self.detector.reset();
        }
        let mut event = VadEvent::new(VadEventType::SpeechEnd);
        let audio = self.speech.take()?;
        // An empty end discards a short pending streaming recognition in VoiceChannel.
        if forced || self.speech_ms >= f64::from(self.config.min_speech_duration_ms) {
            event.audio_bytes = Some(audio.into());
            event.duration_ms = Some(self.speech_ms);
            event.confidence = Some(1.0);
        }
        Some(event)
    }
}
