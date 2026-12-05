use crate::{
    GradiumSttConfig,
    input_trace::InputTrace,
    pcm,
    turn::{Action, Turn},
    wire,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use roomkit_providers_client::realtime::Socket;
use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until};

pub(super) type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;

/// A continuous Gradium recognizer with client-controlled turn boundaries.
#[derive(Debug)]
pub struct GradiumSttProvider {
    config: GradiumSttConfig,
    url: String,
}
impl GradiumSttProvider {
    /// Direct this provider at a local peer for offline integration tests.
    ///
    /// # Errors
    /// Refuses addresses outside loopback.
    #[doc(hidden)]
    pub fn point_at(&mut self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        self.url = wire::loopback(peer, "asr")?;
        Ok(())
    }

    /// Configure a recognizer without opening a connection.
    ///
    /// # Errors
    /// Returns an error for an invalid region, delay or VAD setting.
    pub fn new(config: GradiumSttConfig) -> Result<Self, ChannelError> {
        if config.vad_steps == 0 || !(0.0..=1.0).contains(&config.vad_threshold) {
            return Err("Gradium needs a VAD threshold in 0..=1 and at least one step".into());
        }
        if config.delay_in_frames < 7 {
            return Err("Gradium delay_in_frames must be at least 7".into());
        }
        let url = wire::endpoint(&config.region, "asr")?;
        Ok(Self { config, url })
    }

    async fn start<'a>(
        &'a self,
        mut audio: Audio<'a>,
        language: Option<&str>,
    ) -> Result<Results<'a>, ChannelError> {
        let first = loop {
            match audio.try_next().await? {
                Some(c) if !c.data.is_empty() => break c,
                Some(c) if !c.is_final => {}
                _ => return Ok(stream::empty().boxed()),
            }
        };
        pcm::validate(&first, first.sample_rate)?;
        let rate = first.sample_rate;
        let mut options = serde_json::Map::from_iter([(
            "delay_in_frames".into(),
            self.config.delay_in_frames.into(),
        )]);
        if let Some(lang) = language.or(self.config.language.as_deref()) {
            options.insert("language".into(), lang.into());
        }
        let setup = json!({"type":"setup","model_name":self.config.model_name,
            "input_format":format!("pcm_{rate}"), "json_config":options});
        let start = Instant::now();
        let (socket, _) = wire::open(&self.url, &self.config.api_key, &setup).await?;
        tracing::debug!(target: wire::LATENCY, input_rate_hz = rate, connect_to_ready_ms = start.elapsed().as_millis(), "Gradium STT ready");
        let state = Session {
            socket,
            audio: pcm::packets(first, audio),
            config: &self.config,
            turn: Turn::default(),
            trace: InputTrace::enabled(rate),
            input: Input::Open,
            done: false,
            deadline: Instant::now(),
        };
        Ok(stream::try_unfold(state, Session::next).boxed())
    }
}

#[derive(PartialEq, Eq)]
enum Input {
    Open,
    WaitingToClose,
    Closed,
}

struct Session<'a> {
    socket: Socket,
    audio: pcm::Packets<'a>,
    config: &'a GradiumSttConfig,
    turn: Turn,
    trace: Option<InputTrace>,
    input: Input,
    done: bool,
    deadline: Instant,
}

impl Session<'_> {
    async fn feed(&mut self, packet: Option<bytes::Bytes>) -> Result<(), ChannelError> {
        if let Some(data) = packet {
            wire::write(
                &mut self.socket,
                &json!({"type":"audio","audio":STANDARD.encode(&data)}),
            )
            .await?;
            if let Some(trace) = &mut self.trace {
                trace.written(&data);
            }
        } else if self.turn.pending() {
            self.input = Input::WaitingToClose;
        } else {
            self.close_input().await?;
        }
        Ok(())
    }

    async fn close_input(&mut self) -> Result<(), ChannelError> {
        wire::write(&mut self.socket, &json!({"type":"end_of_stream"})).await?;
        self.input = Input::Closed;
        self.deadline = Instant::now() + wire::IO_TIMEOUT;
        Ok(())
    }

    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        while !self.done {
            tokio::select! {
                msg = wire::receive(&mut self.socket) => {
                    if let Some(words) = self.message(&msg?).await? {
                        return Ok(Some((words, self)));
                    }
                }
                input = self.audio.try_next(), if self.input == Input::Open => {
                    self.feed(input?).await?;
                }
                () = sleep_until(self.deadline), if self.input == Input::Closed || self.turn.pending() => {
                    return Err("timed out waiting for Gradium to finish transcription".into());
                }
            }
        }
        Ok(None)
    }

    async fn message(&mut self, msg: &Value) -> Result<Option<TranscriptionResult>, ChannelError> {
        if msg["type"] == "end_of_stream" {
            if self.input != Input::Closed {
                return Err("Gradium ended transcription before the input closed".into());
            }
            self.done = true;
            return Ok(self.turn.finish());
        }
        if self.input == Input::Closed
            && matches!(
                msg["type"].as_str(),
                Some("text" | "end_text" | "step" | "vad")
            )
        {
            self.deadline = Instant::now() + wire::IO_TIMEOUT;
        }
        if let Some(trace) = &mut self.trace
            && matches!(msg["type"].as_str(), Some("step" | "vad"))
        {
            trace.step();
        }
        let action = self.turn.event(msg, self.config, self.input != Input::Open);
        if self.input == Input::WaitingToClose && !self.turn.pending() {
            self.close_input().await?;
        }
        match action {
            Action::None => Ok(None),
            Action::Words(result) => Ok(Some(result)),
            Action::Flush(id) => {
                wire::write(&mut self.socket, &json!({"type":"flush","flush_id":id})).await?;
                self.deadline = Instant::now() + wire::IO_TIMEOUT;
                Ok(None)
            }
        }
    }
}

impl SttProvider for GradiumSttProvider {
    fn name(&self) -> &'static str {
        "GradiumSTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        true
    }
    fn keeps_stream_across_turns(&self) -> bool {
        true
    }
    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        stream::once(self.start(audio, language))
            .try_flatten()
            .boxed()
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let mut chunk = match audio {
                SttAudio::Chunk(c) => c,
                SttAudio::Frame(f) if f.sample_width == 2 => {
                    let mut c = AudioChunk::new(f.data);
                    c.sample_rate = f.sample_rate;
                    c.channels = f.channels;
                    c
                }
                SttAudio::Frame(_) | SttAudio::Content(_) => {
                    return Err("Gradium STT expects decoded PCM16 audio".into());
                }
            };
            chunk.is_final = true;
            let mut results = self.transcribe_stream(stream::iter([Ok(chunk)]).boxed(), language);
            let mut turns = Vec::new();
            while let Some(result) = results.try_next().await? {
                if result.is_final {
                    turns.push(result.text);
                }
            }
            Ok(TranscriptionResult::new(turns.join(" ")))
        })
    }
}
