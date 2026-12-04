//! Run delivery and synthesis together, keeping the echo reference current.
use super::{
    conversation::{Conversation, VoiceTurn},
    device::{Device, Heard},
};
use futures_util::{StreamExt, TryStreamExt};
use roomkit::{
    CancelOptions, ChannelError,
    model::EventContent,
    voice::{TtsProvider, pipeline::DuplexTurns},
};
use std::future::Future;
use tokio::sync::watch;

pub(super) async fn respond(
    turns: &mut DuplexTurns<'_>,
    room: &Conversation,
    device: &Device,
    tts: &impl TtsProvider,
    voice: Option<&str>,
    turn: VoiceTurn,
    superseded: bool,
) -> Result<(), ChannelError> {
    let VoiceTurn { handle, text } = turn;
    let start = device.begin();
    if superseded {
        drop(text);
    } else {
        let (reference, changes) = watch::channel(String::new());
        let text = text
            .inspect_ok(move |piece| reference.send_modify(|words| words.push_str(piece)))
            .boxed();
        let playback = async {
            let (answer, ()) =
                tokio::try_join!(room.answer(&handle), device.speak(tts, text, voice, start))?;
            if let EventContent::Text(text) = answer.content {
                println!("Claude: {}", text.body);
            }
            Ok(())
        };
        match listen(turns, changes, || device.guard(start), playback).await {
            Ok(false) => return Ok(()),
            Ok(true) => (),
            Err(error) => {
                device.interrupt(start);
                handle.cancel(CancelOptions::default()).await?;
                return Err(error);
            }
        }
    }
    let heard = device.interrupt(start);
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
            changed = reference.changed(), if writing => writing = changed.is_ok(),
            cut = turns.during_playback(&current, &guard, &mut playback) => return cut,
        }
    }
}
