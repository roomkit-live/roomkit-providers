//! Keep capture, echo cancellation and interruptible speaker playback on one native transport.
use super::{input::Audio, output::Text, timing::ReplyTiming};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::{
    ChannelError,
    voice::{
        AudioChunk, CaptureOptions, MockCaptureSource, TtsProvider, VoiceAudio, VoiceBackend,
        VoiceSession, pipeline::PcmRateConverter,
    },
};
use roomkit_providers_local_audio::{AudioDevice, LocalAudioBackend, LocalAudioOptions};
use std::{env, sync::Arc, time::Duration};
use tokio::sync::mpsc;

pub(super) struct Device {
    backend: LocalAudioBackend,
    session: Arc<VoiceSession>,
    rate: u32,
    guard_echo: bool,
    total_samples: std::cell::Cell<Option<u64>>,
    failure: tokio::sync::watch::Receiver<Option<&'static str>>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Heard {
    Nothing,
    Part { ms: u64, percentage: Option<f64> },
    All,
}

impl Heard {
    fn from_samples(samples: u64, total: Option<u64>, rate: u32) -> Self {
        if samples == 0 {
            return Self::Nothing;
        }
        // The last callback can finish before the synthesis future observes the drain.
        if total.is_some_and(|n| samples >= n) {
            return Self::All;
        }
        let percentage = total.map(|n| {
            let tenths = (u128::from(samples) * 1000 + u128::from(n / 2)) / u128::from(n);
            f64::from(u16::try_from(tenths).unwrap_or(1000)) / 10.0
        });
        Self::Part {
            ms: samples.saturating_mul(1000) / u64::from(rate),
            percentage,
        }
    }
}

impl Device {
    pub(super) async fn open(
        session: Arc<VoiceSession>,
        file: Option<Audio>,
    ) -> Result<(Self, Audio), ChannelError> {
        let options = options()?;
        let guard_echo = env::var("AEC").as_deref() != Ok("0") && file.is_none();
        let backend = if file.is_some() {
            LocalAudioBackend::with_capture_source(
                options,
                Arc::new(MockCaptureSource::new(CaptureOptions::default())?),
            )?
        } else {
            LocalAudioBackend::new(options)?
        };
        let (rx, failure) = capture_callbacks(&backend);
        backend
            .accept_shared(Arc::clone(&session), Arc::new(()))
            .await?;
        let (input, output) = device_rates(&session)?;
        let audio = file.unwrap_or_else(|| {
            stream::unfold(rx, move |mut rx| async move {
                rx.recv().await.map(|bytes| {
                    let mut chunk = AudioChunk::new(bytes);
                    chunk.sample_rate = input;
                    (Ok(chunk), rx)
                })
            })
            .boxed()
        });
        Ok((
            Self {
                backend,
                session,
                rate: output,
                guard_echo,
                total_samples: std::cell::Cell::new(None),
                failure,
            },
            audio,
        ))
    }

    pub(super) async fn failed(&self) -> Result<(), ChannelError> {
        let mut failure = self.failure.clone();
        let message = failure
            .wait_for(Option::is_some)
            .await
            .map_err(|_| "local audio closed")?;
        Err(message.unwrap_or("local audio failed").into())
    }

    pub(super) fn begin(&self) -> u64 {
        self.total_samples.set(None);
        self.samples()
    }

    pub(super) fn guard(&self, start: u64) -> bool {
        self.guard_echo && self.samples() > start
    }

    pub(super) fn session(&self) -> &VoiceSession {
        &self.session
    }

    pub(super) fn samples(&self) -> u64 {
        self.backend.rendered_samples(&self.session)
    }
    pub(super) fn interrupt(&self, start: u64, timing: &ReplyTiming) -> Heard {
        self.backend.interrupt(&self.session);
        let played = self.samples().saturating_sub(start);
        if played > 0 {
            timing.rendered();
        }
        Heard::from_samples(played, self.total_samples.get(), self.rate)
    }

    pub(super) async fn speak(
        &self,
        tts: &impl TtsProvider,
        text: Text<'_>,
        voice: Option<&str>,
        start: u64,
        timing: &ReplyTiming,
    ) -> Result<(), ChannelError> {
        let buffered;
        let speech = if tts.supports_streaming_input() {
            tts.synthesize_stream_input(text, voice, None)
        } else {
            buffered = text.try_collect::<Vec<_>>().await?.concat();
            tts.synthesize_stream(&buffered, voice, None)
        };
        let playback =
            super::playback::render(speech, timing, |chunks| self.play_chunks(chunks, start));
        timing
            .observe_speaker(playback, || self.samples() > start)
            .await
    }

    async fn play_chunks(
        &self,
        mut chunks: mpsc::Receiver<AudioChunk>,
        start: u64,
    ) -> Result<(), ChannelError> {
        let mut converter = PcmStream::new(self.rate)?;
        let mut sent = start;
        while let Some(chunk) = chunks.recv().await {
            if chunk.sample_rate != 16_000 || chunk.channels != 1 || chunk.format != "pcm_s16le" {
                return Err("expected mono PCM16 at 16 kHz from synthesis".into());
            }
            self.write(converter.push(chunk.data)?, &mut sent).await?;
        }
        self.write(converter.finish()?, &mut sent).await?;
        self.total_samples.set(Some(sent - start));
        self.backend.end_of_response(&self.session);
        while self.samples() < sent {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(())
    }

    async fn write(&self, mut bytes: bytes::Bytes, sent: &mut u64) -> Result<(), ChannelError> {
        let block = usize::try_from(self.rate)? / 50 * 2;
        while !bytes.is_empty() {
            while sent.saturating_sub(self.samples()) > u64::from(self.rate) / 4 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let pcm = bytes.split_to(bytes.len().min(block.max(2)));
            *sent += pcm.len() as u64 / 2;
            self.backend
                .send_audio(&self.session, VoiceAudio::Bytes(pcm))
                .await?;
        }
        Ok(())
    }
    pub(super) async fn close(&self) -> Result<(), ChannelError> {
        self.backend.close().await
    }
}

fn capture_callbacks(
    backend: &LocalAudioBackend,
) -> (
    mpsc::Receiver<bytes::Bytes>,
    tokio::sync::watch::Receiver<Option<&'static str>>,
) {
    let (tx, rx) = mpsc::channel(128);
    let (failed, failure) = tokio::sync::watch::channel(None);
    let gone = failed.clone();
    let _disconnect = backend.on_client_disconnected(Arc::new(move |_| {
        gone.send_replace(Some("local audio disconnected"));
    }));
    let _audio = backend.on_audio_received(Arc::new(move |_, bytes| {
        if tx.try_send(bytes).is_err() {
            failed.send_replace(Some("local microphone could not keep up"));
        }
        Box::pin(async { Ok(()) })
    }));
    (rx, failure)
}

fn device_rates(session: &VoiceSession) -> Result<(u32, u32), ChannelError> {
    let md = session
        .metadata
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let rate = |key: &str| {
        md.get(key)
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("missing native device rate")
    };
    Ok((
        rate("transport_sample_rate")?,
        rate("transport_output_sample_rate")?,
    ))
}

// A network chunk may end midway through a 16-bit sample.
struct PcmStream {
    converter: PcmRateConverter,
    carry: Option<u8>,
}
impl PcmStream {
    fn new(rate: u32) -> Result<Self, ChannelError> {
        Ok(Self {
            converter: PcmRateConverter::new(16_000, rate)?,
            carry: None,
        })
    }
    fn push(&mut self, mut data: bytes::Bytes) -> Result<bytes::Bytes, ChannelError> {
        if let Some(byte) = self.carry.take() {
            let mut joined = Vec::with_capacity(data.len() + 1);
            joined.push(byte);
            joined.extend_from_slice(&data);
            data = joined.into();
        }
        let aligned = data.len() / 2 * 2;
        let whole = data.split_to(aligned);
        self.carry = data.first().copied();
        self.converter.push(whole)
    }
    fn finish(self) -> Result<bytes::Bytes, ChannelError> {
        let mut converter = self.converter;
        if self.carry.is_some() {
            return Err("synthesis ended with an incomplete PCM16 sample".into());
        }
        Ok(converter.flush())
    }
}

fn options() -> Result<LocalAudioOptions, ChannelError> {
    let aec: Option<Arc<dyn roomkit::voice::AecProvider>> = match env::var("AEC").as_deref() {
        Ok("0") => None,
        #[cfg(feature = "webrtc-aec")]
        Ok("webrtc") | Err(env::VarError::NotPresent) => Some(Arc::new(
            roomkit_providers_local_audio::WebRtcAecProvider::for_speech_recognition(None),
        )),
        #[cfg(not(feature = "webrtc-aec"))]
        Err(env::VarError::NotPresent) => None,
        _ => return Err("use AEC=0 for headphones or build with --features webrtc-aec".into()),
    };
    Ok(LocalAudioOptions {
        aec,
        input_sample_rate: env::var("AUDIO_INPUT_RATE").map_or(Ok(16_000), |v| v.parse())?,
        output_sample_rate: 16_000,
        input_device: env::var("AUDIO_INPUT_DEVICE").ok().map(AudioDevice::Name),
        output_device: env::var("AUDIO_OUTPUT_DEVICE").ok().map(AudioDevice::Name),
        mute_mic_during_playback: false,
        ..LocalAudioOptions::default()
    })
}

#[cfg(test)]
mod tests {
    use super::{Heard, PcmStream};

    #[test]
    fn a_cut_records_only_partially_rendered_answers() {
        assert_eq!(Heard::from_samples(0, None, 16_000), Heard::Nothing);
        assert_eq!(
            Heard::from_samples(16_000, None, 16_000),
            Heard::Part {
                ms: 1000,
                percentage: None
            }
        );
        assert_eq!(
            Heard::from_samples(16_000, Some(48_000), 16_000),
            Heard::Part {
                ms: 1000,
                percentage: Some(33.3)
            }
        );
        assert_eq!(
            Heard::from_samples(16_000, Some(16_000), 16_000),
            Heard::All
        );
    }
    use bytes::Bytes;
    #[test]
    fn a_network_boundary_can_split_a_sample_at_native_and_resampled_rates() {
        let pcm: Vec<_> = (0..2048i16).flat_map(i16::to_le_bytes).collect();
        for rate in [16_000, 48_000] {
            let convert = |block| {
                let mut stream = PcmStream::new(rate).unwrap();
                let mut bytes = Vec::new();
                for chunk in pcm.chunks(block) {
                    bytes.extend(stream.push(Bytes::copy_from_slice(chunk)).unwrap());
                }
                bytes.extend(stream.finish().unwrap());
                bytes
            };
            assert_eq!(convert(127), convert(pcm.len()));
        }
        let mut stream = PcmStream::new(16_000).unwrap();
        stream.push(Bytes::from_static(&[0])).unwrap();
        assert!(stream.finish().is_err());
    }
}
