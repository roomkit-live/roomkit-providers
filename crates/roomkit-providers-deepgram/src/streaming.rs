//! Feed audio and read hypotheses concurrently until Deepgram drains `CloseStream`.
use super::{
    DeepgramInputError, DeepgramSttProvider, audio::Pcm, flux, timing::StreamTiming, transcript,
};
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttProvider, TranscriptionResult},
};
use roomkit_providers_client::realtime::{Socket, dial};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

type Audio<'a> = BoxStream<'a, Result<AudioChunk, ChannelError>>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult, ChannelError>>;

pub(super) fn recognize<'a>(
    provider: &'a DeepgramSttProvider,
    mut audio: Audio<'a>,
    language: Option<&'a str>,
) -> Results<'a> {
    stream::once(async move {
        let Some(first) = first_samples(&mut audio).await? else {
            return Ok::<Results<'_>, ChannelError>(stream::empty().boxed());
        };
        let pcm = Pcm::chunk(&first)?;
        let config = &provider.config;
        let url = if config.is_flux() {
            flux::stream_url(config, &provider.streaming_url, language, pcm)?
        } else {
            config.stream_url(&provider.streaming_url, language, pcm)
        };
        let auth = format!("Token {}", provider.config.api_key);
        let mut timing = StreamTiming::start(pcm);
        let mut socket = dial(url.as_str(), "authorization", &auth, "Deepgram").await?;
        if let Some(t) = &timing {
            t.connected();
        }
        let ended = first.is_final;
        send_audio(&mut socket, first, &mut timing).await?;
        let mut state = Session {
            socket,
            audio,
            pcm,
            ended,
            provider,
            pending_word_end: [None; 2],
            timing,
        };
        if ended {
            state.close_input().await?;
        }
        Ok(stream::try_unfold(state, Session::next_result).boxed())
    })
    .try_flatten()
    .boxed()
}

async fn first_samples(audio: &mut Audio<'_>) -> Result<Option<AudioChunk>, ChannelError> {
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

async fn send_audio(
    socket: &mut Socket,
    chunk: AudioChunk,
    timing: &mut Option<StreamTiming>,
) -> Result<(), ChannelError> {
    if !chunk.data.is_empty() {
        let bytes = chunk.data.len();
        socket.send(Message::Binary(chunk.data)).await?;
        if let Some(t) = timing {
            t.sent(bytes);
        }
    }
    Ok(())
}

struct Session<'a> {
    socket: Socket,
    audio: Audio<'a>,
    pcm: Pcm,
    ended: bool,
    provider: &'a DeepgramSttProvider,
    timing: Option<StreamTiming>,
    pending_word_end: [Option<f64>; 2],
}

impl Session<'_> {
    async fn close_input(&mut self) -> Result<(), ChannelError> {
        if self.provider.config.is_flux() {
            // CloseStream only drains updates on v2. Finalize any active turn first.
            self.socket
                .send(Message::text(r#"{"type":"ForceEndTurn"}"#))
                .await?;
        }
        self.socket
            .send(Message::text(r#"{"type":"CloseStream"}"#))
            .await?;
        Ok(())
    }

    async fn next_result(mut self) -> Result<Option<(TranscriptionResult, Self)>, ChannelError> {
        loop {
            tokio::select! {
                message = self.socket.next() => {
                    let Some(message) = message.transpose()? else { return Ok(None); };
                    match message {
                        Message::Close(Some(frame)) if !matches!(u16::from(frame.code), 1000 | 1001) => {
                            return Err(format!("Deepgram closed the stream with code {}", frame.code).into());
                        }
                        Message::Close(_) => return Ok(None),
                        Message::Text(text) => {
                            if let Some(result) = decode(&text, self.provider.supports_diarization(), &mut self.pending_word_end)? {
                                if let Some(t) = &mut self.timing { t.received(&result); }
                                return Ok(Some((result, self)));
                            }
                        }
                        Message::Ping(_) => self.socket.flush().await?,
                        Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
                    }
                }
                next = self.audio.next(), if !self.ended => {
                    match next.transpose()? {
                        Some(chunk) => {
                            if !chunk.data.is_empty() && Pcm::chunk(&chunk)? != self.pcm {
                                return Err(DeepgramInputError("Deepgram STT requires a fixed sample format per stream").into());
                            }
                            self.ended = chunk.is_final;
                            send_audio(&mut self.socket, chunk, &mut self.timing).await?;
                        }
                        None => self.ended = true,
                    }
                    if self.ended { self.close_input().await?; }
                }
            }
        }
    }
}

fn decode(
    text: &str,
    diarize: bool,
    pending_word_end: &mut [Option<f64>; 2],
) -> Result<Option<TranscriptionResult>, ChannelError> {
    let message: Value = serde_json::from_str(text)?;
    match message.get("type").and_then(Value::as_str) {
        Some("TurnInfo") => flux::turn(&message),
        Some("SpeechStarted") => Ok(Some(TranscriptionResult {
            is_speech_start: true,
            is_final: false,
            ..TranscriptionResult::new("")
        })),
        Some("UtteranceEnd") => {
            Ok(word_gap(&message, pending_word_end).inspect(|_| trace_endpoint("UtteranceEnd")))
        }
        Some("Results") => {
            let final_words = message.get("is_final").and_then(Value::as_bool) == Some(true);
            let speech_end = message.get("speech_final").and_then(Value::as_bool) == Some(true);
            let result = transcript::read(
                message.get("channel").unwrap_or(&Value::Null),
                final_words || speech_end,
                false,
                diarize,
            );
            Ok(result
                .filter(|r| speech_end || !r.text.is_empty())
                .map(|mut r| {
                    // A speech_final result may carry terminal words even with is_final=false.
                    // A boundary without words retains the original segment flag.
                    if r.text.is_empty() {
                        r.is_final = final_words;
                    }
                    if let Some(slot) = channel_slot(&message, "channel_index", pending_word_end) {
                        if speech_end {
                            *slot = None;
                        } else if final_words {
                            *slot = r
                                .words
                                .last()
                                .and_then(|w| w.get("end"))
                                .and_then(Value::as_f64);
                        }
                    }
                    if speech_end {
                        trace_endpoint("speech_final");
                    }
                    r.is_speech_end = speech_end;
                    r
                }))
        }
        Some("Error") => Err(format!(
            "Deepgram stream error: {}",
            message
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
        )
        .into()),
        _ => Ok(None),
    }
}

fn trace_endpoint(signal: &'static str) {
    tracing::debug!(target: "roomkit_providers_deepgram::endpoint", signal, "Deepgram endpoint");
}

// PCM input has at most two channels. Deepgram sends [index, count] and
// uses different field names on Results and UtteranceEnd.
fn channel_slot<'a>(
    message: &Value,
    field: &str,
    pending: &'a mut [Option<f64>; 2],
) -> Option<&'a mut Option<f64>> {
    let index = if let Some(channel) = message.get(field) {
        usize::try_from(channel.get(0)?.as_u64()?).ok()?
    } else {
        0
    };
    pending.get_mut(index)
}

fn word_gap(message: &Value, pending: &mut [Option<f64>; 2]) -> Option<TranscriptionResult> {
    let slot = channel_slot(message, "channel", pending)?;
    let end = message.get("last_word_end")?.as_f64()?;
    let word = (*slot)?;
    // Ignore a delayed gap for an older word or the server's -1 sentinel.
    if end < 0.0 || (end - word).abs() >= 0.001 {
        return None;
    }
    *slot = None;
    Some(TranscriptionResult {
        is_final: false,
        is_speech_end: true,
        ..TranscriptionResult::new("")
    })
}

#[cfg(test)]
mod tests {
    use super::decode;
    use serde_json::json;

    #[test]
    fn speech_started_precedes_words() {
        let message = r#"{"type":"SpeechStarted","channel":[0],"timestamp":0.3}"#;
        let event = decode(message, false, &mut [None; 2]).unwrap().unwrap();
        assert!(event.is_speech_start);
        assert!(!event.is_final && !event.is_speech_end && event.text.is_empty());
    }

    #[test]
    fn a_word_gap_ends_only_its_pending_final_segment_once() {
        let mut pending = [None; 2];
        let mut read =
            |msg: serde_json::Value| decode(&msg.to_string(), false, &mut pending).unwrap();
        let words = |end, speech_final| json!({"type":"Results", "is_final":true, "speech_final":speech_final, "channel":{"alternatives":[{"transcript":"hello", "words":[{"end":end}]}]}});
        let gap = |end| json!({"type":"UtteranceEnd","last_word_end":end});
        read(words(1.5, true));
        assert!(read(gap(1.5)).is_none());
        read(words(3.5, false));
        assert!(read(gap(1.5)).is_none());
        assert!(read(gap(-1.0)).is_none());
        let boundary = read(gap(3.5)).unwrap();
        assert!(boundary.is_speech_end && !boundary.is_final && boundary.text.is_empty());
        assert!(read(gap(3.5)).is_none());
    }

    #[test]
    fn stereo_word_gaps_follow_each_channels_own_words() {
        let mut pending = [None; 2];
        let mut read =
            |msg: serde_json::Value| decode(&msg.to_string(), false, &mut pending).unwrap();
        for (channel, endpoint) in [(0, false), (1, false), (1, true)] {
            read(
                json!({"type":"Results","channel_index":[channel,2],"is_final":true,"speech_final":endpoint,"channel":{"alternatives":[{"transcript":"hello","words":[{"end":2.5}]}]}}),
            );
        }
        for (channel, expected) in [(1, false), (2, false), (0, true), (0, false)] {
            assert_eq!(
                read(json!({"type":"UtteranceEnd", "channel":[channel,2], "last_word_end":2.5}))
                    .is_some(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn terminal_nova_words_complete_the_room_turn_even_when_is_final_is_false() {
        use futures_util::{StreamExt, stream};
        use roomkit::voice::pipeline::DuplexTurns;

        for prefix in [None, Some("the")] {
            let mut pending = [None; 2];
            let mut results = Vec::new();
            for (text, is_final, speech_final) in
                [(prefix, true, false), (Some("answer"), false, true)]
            {
                if let Some(text) = text {
                    let event = json!({"type":"Results", "is_final":is_final, "speech_final":speech_final,
                        "channel":{"alternatives":[{"transcript":text,"words":[{"word":text,"end":1.0}]}]}});
                    results.push(Ok(decode(&event.to_string(), false, &mut pending)
                        .unwrap()
                        .unwrap()));
                }
            }
            assert!(
                decode(
                    r#"{"type":"UtteranceEnd","last_word_end":1.0}"#,
                    false,
                    &mut pending
                )
                .unwrap()
                .is_none()
            );
            let mut turns = DuplexTurns::new(stream::iter(results).boxed());
            assert_eq!(
                turns.next_turn().await.unwrap().as_deref(),
                Some(if prefix.is_some() {
                    "the answer"
                } else {
                    "answer"
                })
            );
            assert!(turns.next_turn().await.unwrap().is_none());
        }
    }

    #[test]
    fn a_pause_can_follow_a_final_segment_without_repeating_words() {
        for (text, final_words, speech_end) in [
            ("one part", true, false),
            ("last part", true, true),
            ("", false, true),
            ("", true, false),
        ] {
            let msg = json!({"type":"Results","channel":{"alternatives":[{"transcript":text}]},"is_final":final_words,"speech_final":speech_end});
            let result = decode(&msg.to_string(), false, &mut [None; 2]).unwrap();
            assert_eq!(
                result.map(|r| (r.text, r.is_final, r.is_speech_end)),
                (!text.is_empty() || speech_end).then(|| (
                    text.to_string(),
                    final_words,
                    speech_end
                ))
            );
        }
    }
}
