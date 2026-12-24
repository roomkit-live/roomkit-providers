//! Realtime transcription with explicit commits and concurrent input and output.
use crate::{
    AzureMAIInputError, AzureMAISTTError as Failure, AzureMAISTTProvider, Result, Results,
    events::{Transcript, checked},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    future::BoxFuture,
    stream::{self, SplitSink, SplitStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TranscriptionResult},
};
use roomkit_providers_client::realtime::{Socket, UpgradeRefusal, dial};
use roomkit_providers_speech::{Audio, linear_mono_pcm16};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};
use tokio_tungstenite::tungstenite::Message;

type Reader = SplitStream<Socket>;
type Writer = SplitSink<Socket, Message>;

async fn receive(input: &mut Reader) -> Result<Value> {
    loop {
        match input.next().await {
            Some(Ok(Message::Text(text))) => {
                let event = serde_json::from_str(&text)
                    .map_err(|_| Failure::new("invalid MAI-Transcribe JSON", false))?;
                return checked(event);
            }
            Some(Ok(Message::Close(frame))) => {
                return Err(Failure::closed(frame.map(|f| u16::from(f.code))).into());
            }
            None | Some(Err(_)) => return Err(Failure::closed(None).into()),
            Some(Ok(_)) => {}
        }
    }
}

async fn wait_for(input: &mut Reader, kind: &str, budget: Duration) -> Result<()> {
    timeout(budget, async {
        while receive(input).await?.get("type").and_then(Value::as_str) != Some(kind) {}
        Ok(())
    })
    .await
    .map_err(|_| Failure::new("MAI-Transcribe handshake timed out", true))?
}

async fn connect(
    provider: &AzureMAISTTProvider,
    rate: u32,
    language: Option<&str>,
) -> Result<(Writer, Reader)> {
    let cfg = &provider.config;
    let budget = Duration::from_secs_f64(cfg.handshake_timeout_s);
    let socket = timeout(
        budget,
        dial(
            provider.url.as_str(),
            "api-key",
            &cfg.api_key,
            "AzureMAISTT",
        ),
    )
    .await
    .map_err(|_| Failure::new("MAI-Transcribe connection timed out", true))?
    .map_err(|e| {
        Failure::handshake(
            e.downcast_ref::<UpgradeRefusal>()
                .map(|s| s.status.as_u16()),
        )
    })?;
    let (mut writer, mut reader) = socket.split();
    wait_for(&mut reader, "session.created", budget).await?;
    // Omission enables automatic detection. Some deployments reject JSON null.
    let transcription = match language {
        Some(code) => json!({"model":cfg.deployment,"language":code}),
        None => json!({"model":cfg.deployment}),
    };
    let update = json!({
        "type": "session.update",
        "session": {"type":"transcription", "audio": {"input":{
            "format":{"type":"audio/pcm","rate":rate},
            "transcription":transcription,
            "turn_detection":null,
            "noise_reduction":null
        }}}
    });
    write(&mut writer, update, budget).await?;
    wait_for(&mut reader, "session.updated", budget).await?;
    Ok((writer, reader))
}

async fn write(writer: &mut Writer, event: Value, budget: Duration) -> Result<()> {
    timeout(budget, writer.send(Message::text(event.to_string())))
        .await
        .map_err(|_| Failure::new("MAI-Transcribe write timed out", true))?
        .map_err(|_| Failure::closed(None))?;
    Ok(())
}

const BAD_PCM: AzureMAIInputError =
    AzureMAIInputError("expected complete mono or stereo PCM16 frames");

fn validate(chunk: &AudioChunk) -> Result<()> {
    if chunk.sample_rate == 0
        || !matches!(chunk.channels, 1 | 2)
        || !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
        || !chunk
            .data
            .len()
            .is_multiple_of(2 * usize::from(chunk.channels))
    {
        return Err(BAD_PCM.into());
    }
    Ok(())
}

// Convert at most a second at once, even if the caller passes a long recording
// as a single block. The socket accepts at most 100 ms per append here.
async fn append(writer: &mut Writer, mut chunk: AudioChunk, rate: u32) -> Result<()> {
    validate(&chunk)?;
    let source_bytes =
        usize::try_from(chunk.sample_rate)?.saturating_mul(2 * usize::from(chunk.channels));
    let second = usize::try_from(rate)? * 2;
    while !chunk.data.is_empty() {
        let input = AudioChunk {
            data: chunk.data.split_to(chunk.data.len().min(source_bytes)),
            ..chunk.clone()
        };
        let pcm = linear_mono_pcm16(input, rate, second).map_err(|_| BAD_PCM)?;
        for block in pcm.chunks(second / 10) {
            let event =
                json!({"type": "input_audio_buffer.append", "audio": STANDARD.encode(block)});
            write(writer, event, Duration::from_secs(15)).await?;
        }
    }
    Ok(())
}

async fn upload(
    mut writer: Writer,
    first: AudioChunk,
    mut audio: Audio<'_>,
    rate: u32,
) -> Result<Option<ChannelError>> {
    let mut chunk = first;
    let budget = Duration::from_secs(15);
    let failure = loop {
        let end = chunk.is_final;
        if !chunk.data.is_empty() {
            append(&mut writer, chunk, rate).await?;
        }
        if end {
            break None;
        }
        chunk = match audio.next().await {
            Some(Ok(next)) => next,
            Some(Err(error)) => break Some(error),
            None => break None,
        };
    };
    write(
        &mut writer,
        json!({"type":"input_audio_buffer.commit"}),
        budget,
    )
    .await?;
    Ok(failure)
}

struct Session<'a> {
    reader: Reader,
    sender: BoxFuture<'a, Result<Option<ChannelError>>>,
    stop: watch::Receiver<bool>,
    transcript: Transcript,
    final_wait: Duration,
    deadline: Option<Instant>,
    input_error: Option<ChannelError>,
    done: bool,
}

impl Session<'_> {
    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>> {
        while !self.done {
            let deadline = self.deadline;
            tokio::select! {
                biased;
                _ = self.stop.changed() => return Err(cancelled()),
                () = async {
                    if let Some(end) = deadline { tokio::time::sleep_until(end).await; }
                }, if deadline.is_some() => {
                    return Err(Failure::new("MAI-Transcribe sent no final transcript within the deadline", true).into());
                }
                outcome = &mut self.sender, if deadline.is_none() => {
                    self.input_error = outcome?;
                    self.deadline = Some(Instant::now() + self.final_wait);
                }
                event = receive(&mut self.reader) => {
                    if let Some(result) = self.transcript.accept(&event?) {
                        self.done = result.is_final;
                        if self.done && self.deadline.is_none() {
                            return Err(Failure::new("MAI-Transcribe completed before commit", false).into());
                        }
                        if !result.text.is_empty() {
                            return Ok(Some((result, self)));
                        }
                    }
                }
            }
        }
        // Deliver any words the service accepted before the microphone failed.
        self.input_error.map_or(Ok(None), Err)
    }
}

fn cancelled() -> ChannelError {
    Failure::new("MAI-Transcribe provider closed", false).into()
}

async fn first_audio(audio: &mut Audio<'_>) -> Result<Option<AudioChunk>> {
    while let Some(chunk) = audio.try_next().await? {
        if !chunk.data.is_empty() {
            return Ok(Some(chunk));
        }
        if chunk.is_final {
            break;
        }
    }
    Ok(None)
}

pub(super) fn recognize<'a>(
    provider: &'a AzureMAISTTProvider,
    mut audio: Audio<'a>,
    language: Option<&'a str>,
    target_rate: Option<u32>,
) -> Results<'a> {
    let mut stop = provider.stop.subscribe();
    stream::once(async move {
        if *stop.borrow() {
            return Err(cancelled());
        }
        let language = provider.config.language_for(language)?;
        let first = tokio::select! {
            _ = stop.changed() => return Err(cancelled()),
            first = first_audio(&mut audio) => first?,
        };
        let Some(first) = first else {
            return Ok::<Results<'_>, ChannelError>(stream::empty().boxed());
        };
        validate(&first)?;
        let rate = target_rate.unwrap_or(if first.sample_rate == 24_000 {
            24_000
        } else {
            16_000
        });
        let (writer, reader) = tokio::select! {
            _ = stop.changed() => return Err(cancelled()),
            result = connect(provider,rate,language) => result?,
        };
        let session = Session {
            reader,
            sender: Box::pin(upload(writer, first, audio, rate)),
            stop,
            transcript: Transcript::default(),
            final_wait: Duration::from_secs_f64(provider.config.final_timeout_s),
            deadline: None,
            input_error: None,
            done: false,
        };
        Ok(stream::try_unfold(session, Session::next).boxed())
    })
    .try_flatten()
    .boxed()
}
