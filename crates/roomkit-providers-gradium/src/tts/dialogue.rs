//! Full-Duplex TTS. One WebSocket holds the whole cast and script.
use super::{Audio, DRAIN_TIMEOUT, GradiumTtsProvider};
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, DialogueTurn, check_dialogue},
};
use serde_json::json;
use std::collections::BTreeMap;
use tokio::time::{Instant, sleep_until};

mod connection;
mod event;
use connection::Connection;
pub use event::GradiumDialogueEvent;

type Voices = BTreeMap<String, String>;
type Turns<'a> = BoxStream<'a, Result<DialogueTurn, ChannelError>>;
type Events<'a> = BoxStream<'a, Result<GradiumDialogueEvent, ChannelError>>;

const STYLES: &str = "affectionate angry assertive disappointed disgusted dramatic embarrassed \
    flirtatious frustrated guilty happy hesitant playful sad sarcastic screaming shouting soothing \
    surprised whispering apologetic bored calm confused curious encouraging excited mumbling \
    nostalgic proud relieved none";

fn validate(turn: &DialogueTurn) -> Result<(), ChannelError> {
    if turn.text.trim().is_empty() {
        return Err("Empty dialogue line".into());
    }
    if let Some(style) = &turn.style
        && !STYLES.split_whitespace().any(|s| s == style)
    {
        return Err("Unsupported Gradium dialogue style".into());
    }
    Ok(())
}

impl GradiumTtsProvider {
    /// Set the maximum gap between dialogue speakers in 80 ms steps.
    ///
    /// # Errors
    /// Rejects gaps above 250 steps.
    pub fn with_turn_gap(mut self, gap: u8) -> Result<Self, ChannelError> {
        if gap > 250 {
            return Err("turn_gap must be between 0 and 250".into());
        }
        self.turn_gap = Some(gap);
        Ok(self)
    }

    /// Adjust pauses within dialogue turns.
    ///
    /// # Errors
    /// Rejects non-finite values or values outside -2 to 5.
    pub fn with_padding_bonus(mut self, padding: f64) -> Result<Self, ChannelError> {
        if !(-2.0..=5.0).contains(&padding) {
            return Err("padding_bonus must be between -2 and 5".into());
        }
        self.padding_bonus = Some(padding);
        Ok(self)
    }

    /// Stream timed words and either mixed or per-speaker PCM from one conversation.
    /// Declare two or three voice IDs up front. Their keys in sorted order number
    /// the speakers. Dropping the stream releases the input and socket.
    pub fn dialogue_events<'a>(
        &'a self,
        turns: Turns<'a>,
        voices: &'a Voices,
        separate_output_streams: bool,
    ) -> Events<'a> {
        self.events(
            turns,
            voices.keys().map(String::as_str).collect(),
            voices,
            separate_output_streams,
        )
    }

    pub(super) fn script<'a>(&'a self, turns: &'a [DialogueTurn], voices: &'a Voices) -> Audio<'a> {
        stream::once(async move {
            let names = check_dialogue(turns, voices, 3, "GradiumTTS")?;
            for turn in turns {
                validate(turn)?;
            }
            let lines = stream::iter(turns.iter().cloned().map(Ok)).boxed();
            Ok::<_, ChannelError>(mix(self.events(lines, names, voices, false), self.rate))
        })
        .try_flatten()
        .boxed()
    }

    fn events<'a>(
        &'a self,
        turns: Turns<'a>,
        names: Vec<&'a str>,
        voices: &'a Voices,
        separate: bool,
    ) -> Events<'a> {
        stream::once(async move {
            if !(2..=3).contains(&names.len()) {
                return Err("Gradium dialogue needs two or three speakers".into());
            }
            let ids = names
                .iter()
                .map(|&name| {
                    voices
                        .get(name)
                        .filter(|id| {
                            !name.trim().is_empty() && !id.trim().is_empty() && *id != "default"
                        })
                        .ok_or("Gradium dialogue requires a voice ID for each speaker")
                })
                .collect::<Result<Vec<_>, _>>()?;
            if self.output.format != "pcm_s16le" {
                return Err("Gradium dialogue requires PCM or WAV".into());
            }
            let (first, others) = ids.split_first().ok_or("Missing dialogue voices")?;
            let mut options = self.settings.clone();
            if options
                .get("only_audio")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                return Err("Gradium dialogue requires JSON messages".into());
            }
            if options
                .get("turn_gap")
                .is_some_and(|v| v.as_u64().is_none_or(|n| n > 250))
            {
                return Err("invalid Gradium turn_gap".into());
            }
            if options
                .get("padding_bonus")
                .is_some_and(|v| v.as_f64().is_none_or(|n| !(-2.0..=5.0).contains(&n)))
            {
                return Err("invalid Gradium padding_bonus".into());
            }
            options.insert("separate_output_streams".into(), json!(separate));
            if let Some(gap) = self.turn_gap {
                options.insert("turn_gap".into(), json!(gap));
            }
            if let Some(padding) = self.padding_bonus {
                options.insert("padding_bonus".into(), json!(padding));
            }
            let setup = json!({"type":"setup","model_name":"full-duplex-tts","voice_id":first,
                "additional_voice_ids":others,"output_format":format!("pcm_{}",self.rate),
                "json_config":options});
            let socket = self.connect(&setup).await?;
            let session = Session {
                socket: Connection::start(socket),
                turns,
                names,
                rate: self.rate,
                separate,
                previous: None,
                heard: false,
                drain: None,
            };
            Ok::<_, ChannelError>(stream::try_unfold(session, Session::next).boxed())
        })
        .try_flatten()
        .boxed()
    }
}

pub(super) fn mix(events: Events<'_>, rate: u32) -> Audio<'_> {
    stream::try_unfold(Some(events), move |state| async move {
        let Some(mut events) = state else {
            return Ok::<_, ChannelError>(None);
        };
        while let Some(event) = events.try_next().await? {
            if let Some(chunk) = event.audio {
                return Ok(Some((chunk, Some(events))));
            }
        }
        let mut end = AudioChunk::new(bytes::Bytes::new());
        end.sample_rate = rate;
        end.is_final = true;
        Ok(Some((end, None)))
    })
    .boxed()
}

struct Session<'a> {
    socket: Connection,
    turns: Turns<'a>,
    names: Vec<&'a str>,
    rate: u32,
    separate: bool,
    previous: Option<usize>,
    heard: bool,
    drain: Option<Instant>,
}

impl Session<'_> {
    async fn feed(&mut self, turn: Option<DialogueTurn>) -> Result<(), ChannelError> {
        if let Some(turn) = turn {
            validate(&turn)?;
            let speaker = self
                .names
                .iter()
                .position(|&name| name == turn.speaker)
                .ok_or("Unmapped dialogue speaker")?;
            // Gradium retains an emotion across consecutive lines of one speaker.
            let style = turn
                .style
                .as_deref()
                .or_else(|| (self.previous == Some(speaker)).then_some("none"));
            let text = if let Some(style) = style {
                format!("[{style}] {}", turn.text)
            } else {
                turn.text
            };
            self.socket
                .write(json!({"type":"text","speaker_id":speaker,"text":text}))
                .await?;
            self.previous = Some(speaker);
        } else {
            if self.previous.is_none() {
                return Err("Empty dialogue".into());
            }
            self.socket.write(json!({"type":"end_of_stream"})).await?;
            self.drain = Some(Instant::now() + DRAIN_TIMEOUT);
        }
        Ok(())
    }

    async fn next(mut self) -> Result<Option<(GradiumDialogueEvent, Self)>, ChannelError> {
        loop {
            let msg = tokio::select! {
                message=self.socket.receive()=>message?,
                line=self.turns.try_next(), if self.drain.is_none()=>{self.feed(line?).await?;continue;}
                ()=sleep_until(self.drain.unwrap_or_else(Instant::now)), if self.drain.is_some()=>{
                    return Err("Timed out draining Gradium dialogue".into());
                }
            };
            if msg.get("type").and_then(serde_json::Value::as_str) == Some("end_of_stream") {
                if self.drain.is_none() || !self.heard {
                    return Err("Gradium ended dialogue prematurely".into());
                }
                return Ok(None);
            }
            if let Some(event) = event::decode(&msg, &self.names, self.separate, self.rate)? {
                if event.audio.is_some() {
                    self.heard = true;
                    if self.drain.is_some() {
                        self.drain = Some(Instant::now() + DRAIN_TIMEOUT);
                    }
                }
                return Ok(Some((event, self)));
            }
        }
    }
}
