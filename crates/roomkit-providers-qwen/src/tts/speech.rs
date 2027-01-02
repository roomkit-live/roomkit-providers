//! One reply: text in, audio out, in as many tasks as the pauses of the text ask for.
use super::{NAME, QwenAudioTTSProvider};
use crate::{
    Result,
    service::{lost, unreadable},
    task::{Event, Task, parse},
};
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::voice::AudioChunk;
use roomkit_providers_client::realtime::{Socket, send};
use roomkit_providers_speech::{Audio, duplex::Text, has_speech};
use serde_json::json;
use std::time::Duration;
use tokio::time::{Instant, sleep_until};
use tokio_tungstenite::tungstenite::Message;

/// The service drops a task that receives no text for 23 seconds. A model
/// that calls a tool in the middle of its answer can pause for longer.
const PAUSE: Duration = Duration::from_secs(18);
/// The most characters in one command.
const TEXT_LIMIT: usize = 20_000;

struct Turn {
    task: Task,
    socket: Socket,
    /// When the service last received a command.
    fed: Instant,
    /// When the wait for more audio ends, once the text of the task is complete.
    deadline: Option<Instant>,
    /// Text without a sound that no word has followed yet.
    held: String,
}

struct Speech<'a> {
    provider: &'a QwenAudioTTSProvider,
    voice: &'a str,
    /// `None` once the caller's text has ended.
    text: Option<Text<'a>>,
    turn: Option<Turn>,
    /// The first half of a sample cut between two frames.
    half: Option<u8>,
    timeout: Duration,
}

pub(super) fn speak<'a>(
    provider: &'a QwenAudioTTSProvider,
    text: Text<'a>,
    voice: &'a str,
) -> Audio<'a> {
    let speech = Speech {
        provider,
        voice,
        text: Some(text),
        turn: None,
        half: None,
        timeout: Duration::from_secs_f64(provider.config.timeout_s),
    };
    stream::try_unfold(speech, Speech::next).boxed()
}

impl Speech<'_> {
    async fn next(mut self) -> Result<Option<(AudioChunk, Self)>> {
        loop {
            if self.turn.is_none() && !Box::pin(self.begin()).await? {
                return Ok(None);
            }
            if let Some(chunk) = self.advance().await? {
                return Ok(Some((chunk, self)));
            }
        }
    }

    /// Start a task with the next words. False once nothing is left to say.
    async fn begin(&mut self) -> Result<bool> {
        let Some(text) = &mut self.text else {
            return Ok(false);
        };
        let mut words = String::new();
        let mut ended = false;
        let mut started = None;
        let (provider, voice) = (self.provider, self.voice);
        // The first words often take as long to come as the connection.
        let start = async {
            let (task, socket) = provider.start(voice).await?;
            Ok::<_, roomkit::ChannelError>((task, socket, Instant::now()))
        };
        tokio::pin!(start);
        while started.is_none() || !(ended || speakable(&words)) {
            tokio::select! {
                ready = &mut start, if started.is_none() => started = Some(ready?),
                piece = text.try_next(), if !(ended || speakable(&words)) => match piece? {
                    Some(piece) => words.push_str(&piece),
                    None => ended = true,
                },
            }
            if ended && !speakable(&words) {
                self.text = None;
                return Ok(false);
            }
        }
        let Some((mut task, mut socket, mut fed)) = started else {
            return Ok(false);
        };
        if fed.elapsed() >= PAUSE {
            (task, socket) = provider.start(voice).await?;
            fed = Instant::now();
        }
        if ended {
            self.text = None;
        }
        let mut turn = Turn {
            task,
            socket,
            fed,
            deadline: None,
            held: String::new(),
        };
        turn.say(&words).await?;
        if ended {
            turn.finish(self.timeout).await?;
        }
        self.turn = Some(turn);
        Ok(true)
    }

    /// Wait for the next event of the task, whichever side it comes from.
    async fn advance(&mut self) -> Result<Option<AudioChunk>> {
        let Some(turn) = &mut self.turn else {
            return Ok(None);
        };
        let Some(deadline) = turn.deadline else {
            let Some(text) = &mut self.text else {
                turn.finish(self.timeout).await?;
                return Ok(None);
            };
            tokio::select! {
                message = turn.socket.next() => return self.receive(message),
                piece = text.try_next() => match piece? {
                    Some(piece) => turn.say(&piece).await?,
                    None => self.text = None,
                },
                // Speak what is written and leave the rest to another task.
                () = sleep_until(turn.fed + PAUSE) => turn.finish(self.timeout).await?,
            }
            return Ok(None);
        };
        tokio::select! {
            message = turn.socket.next() => {
                turn.deadline = Some(Instant::now() + self.timeout);
                self.receive(message)
            }
            () = sleep_until(deadline) => Err(lost(NAME)),
        }
    }

    fn receive(
        &mut self,
        message: Option<std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>,
    ) -> Result<Option<AudioChunk>> {
        let message = message.and_then(std::result::Result::ok);
        match message.ok_or_else(|| lost(NAME))? {
            Message::Binary(data) => Ok(self.samples(data)),
            Message::Text(text) => {
                let event = parse(&text, NAME)?;
                let Some(turn) = &self.turn else {
                    return Ok(None);
                };
                if matches!(turn.task.read(&event)?, Event::Finished) {
                    let complete = turn.deadline.is_some();
                    let turn = self.turn.take();
                    if !complete || self.half.take().is_some() {
                        return Err(unreadable(NAME));
                    }
                    if let Some(turn) = turn {
                        self.provider.keep(turn.socket);
                    }
                }
                Ok(None)
            }
            Message::Close(_) => Err(lost(NAME)),
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => Ok(None),
        }
    }

    /// Whole samples: a frame can end in the middle of one.
    fn samples(&mut self, data: Bytes) -> Option<AudioChunk> {
        let mut data = if let Some(half) = self.half.take() {
            let mut joined = BytesMut::with_capacity(data.len() + 1);
            joined.extend_from_slice(&[half]);
            joined.extend_from_slice(&data);
            joined.freeze()
        } else {
            data
        };
        if !data.len().is_multiple_of(2) {
            self.half = data.split_off(data.len() - 1).first().copied();
        }
        (!data.is_empty()).then(|| AudioChunk {
            sample_rate: self.provider.config.sample_rate,
            ..AudioChunk::new(data)
        })
    }
}

/// Whether the service has something to say before the silent end of a text.
fn speakable(text: &str) -> bool {
    has_speech(text.trim_end_matches(is_silent))
}

/// Spaces, and the emojis the service skips.
fn is_silent(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '\u{200d}' | '\u{2600}'..='\u{27bf}' | '\u{2b50}' | '\u{fe0f}' | '\u{1f000}'..='\u{1faff}')
}

impl Turn {
    /// The voice makes up a syllable for a space or an emoji that ends the
    /// text, so they wait for the next words and are dropped without any.
    async fn say(&mut self, text: &str) -> Result<()> {
        let mut text = std::mem::take(&mut self.held) + text;
        self.held = text.split_off(text.trim_end_matches(is_silent).len());
        let mut rest = &*text;
        while !rest.is_empty() {
            let end = rest.char_indices().nth(TEXT_LIMIT).map(|(at, _)| at);
            let (part, after) = rest.split_at(end.unwrap_or(rest.len()));
            let command = self.task.more(&json!({"text": part}));
            self.command(&command).await?;
            rest = after;
        }
        Ok(())
    }

    /// Ask for the audio of everything said so far.
    async fn finish(&mut self, patience: Duration) -> Result<()> {
        let command = self.task.finish();
        self.command(&command).await?;
        self.deadline = Some(Instant::now() + patience);
        Ok(())
    }

    async fn command(&mut self, command: &serde_json::Value) -> Result<()> {
        send(&mut self.socket, command)
            .await
            .map_err(|_| lost(NAME))?;
        self.fed = Instant::now();
        Ok(())
    }
}
