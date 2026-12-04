//! Run delivery and synthesis together, keeping the echo reference current.
use super::{
    conversation::{Conversation, VoiceTurn},
    device::{Device, Heard},
    output::Text,
    timing::ReplyTiming,
};
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use roomkit::{
    CancelOptions, ChannelError, DeliveryHandle,
    voice::{AudioChunk, TtsProvider, pipeline::DuplexTurns},
};
use std::future::Future;
use tokio::sync::{mpsc, watch};

pub(super) async fn respond(
    turns: &mut DuplexTurns<'_>,
    room: &Conversation,
    device: &Device,
    tts: &impl TtsProvider,
    voice: Option<&str>,
    turn: VoiceTurn,
    superseded: bool,
) -> Result<(), ChannelError> {
    let VoiceTurn {
        handle,
        text,
        timing,
    } = turn;
    let start = device.begin();
    if superseded {
        drop(text);
    } else {
        let (reference, changes) = watch::channel(String::new());
        let text = text
            .inspect_ok(move |piece| reference.send_modify(|words| words.push_str(piece)))
            .boxed();
        let playback = deliver(room, &handle, text, |text| {
            device.speak(tts, text, voice, start, &timing)
        });
        match listen(turns, changes, || device.guard(start), playback).await {
            Ok(false) => return Ok(()),
            Ok(true) => (),
            Err(error) => {
                device.interrupt(start, &timing);
                handle.cancel(CancelOptions::default()).await?;
                return Err(error);
            }
        }
    }
    let heard = device.interrupt(start, &timing);
    let (result, _) = turns
        .during_reply(async { Ok(handle.cancel(CancelOptions::default()).await?) })
        .await?;
    if let Some(answer) = room.spoken(result)? {
        match heard {
            Heard::Nothing => room.superseded(&answer).await?,
            Heard::Part { ms, percentage } => {
                println!("Interrupted after {ms} ms.");
                room.interrupted(&answer, ms, percentage, device.session())
                    .await?;
            }
            Heard::All => (),
        }
    }
    Ok(())
}

/// Run delivery while forwarding text to the speech output.
pub(super) async fn deliver<F>(
    room: &Conversation,
    handle: &DeliveryHandle,
    mut text: Text<'static>,
    speak: impl FnOnce(Text<'static>) -> F,
) -> Result<(), ChannelError>
where
    F: Future<Output = Result<(), ChannelError>>,
{
    // An unconditional reply can open the TTS connection during generation.
    // With a speaking policy, wait for text so silent turns never start synthesis.
    let speech = async {
        if room.has_speak_policy() {
            let Some(first) = text.try_next().await? else {
                return Ok(());
            };
            text = futures_util::stream::iter([Ok(first)]).chain(text).boxed();
        }
        speak(text).await
    };
    tokio::try_join!(room.answer(handle), speech)?;
    Ok(())
}

pub(super) async fn listen(
    turns: &mut DuplexTurns<'_>,
    mut reference: watch::Receiver<String>,
    guard: impl Fn() -> bool,
    playback: impl Future<Output = Result<(), ChannelError>>,
) -> Result<bool, ChannelError> {
    tokio::pin!(playback);
    let mut writing = true;
    loop {
        let current = reference.borrow_and_update().clone();
        tokio::select! {
            biased;
            changed = reference.changed(), if writing => writing = changed.is_ok(),
            cut = turns.during_playback(&current, &guard, &mut playback) => return cut,
        }
    }
}

/// Pull synthesis concurrently with the paced speaker. The small queue applies
/// backpressure to a fast provider and drops with the turn on interruption.
pub(super) async fn render<F>(
    mut speech: BoxStream<'_, Result<AudioChunk, ChannelError>>,
    timing: &ReplyTiming,
    play: impl FnOnce(mpsc::Receiver<AudioChunk>) -> F,
) -> Result<(), ChannelError>
where
    F: Future<Output = Result<(), ChannelError>>,
{
    let (tx, rx) = mpsc::channel(4);
    let receive = async move {
        while let Some(chunk) = speech.try_next().await? {
            if !chunk.data.is_empty() {
                timing.received_pcm();
            }
            tx.send(chunk).await.map_err(|_| "speaker closed")?;
        }
        Ok(())
    };
    tokio::try_join!(receive, play(rx))?;
    Ok(())
}
