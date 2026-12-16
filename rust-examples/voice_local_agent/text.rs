//! Take typed turns through the same room as microphone transcripts.
use super::{Assistant, Conversation, ReplyTiming};
use futures_util::TryStreamExt;
use roomkit::ChannelError;
use roomkit::model::ChannelType;
use std::{
    io::{self, BufRead},
    sync::Arc,
    thread,
};
use tokio::sync::mpsc;

pub(super) async fn run() -> Result<(), ChannelError> {
    let room = Conversation::open(Assistant::from_env().await?, ChannelType::CLI).await?;
    println!("Type a turn on each line. Press Ctrl+D or Ctrl+C to quit.");
    let result = tokio::select! {
        result = read_turns(&room) => result,
        stopped = tokio::signal::ctrl_c() => stopped.map_err(Into::into),
    };
    result.and(room.close().await)
}

async fn read_turns(room: &Conversation) -> Result<(), ChannelError> {
    let (tx, mut rx) = mpsc::channel(1);
    // A blocking terminal read must not hold the async runtime open on Ctrl+C.
    thread::Builder::new()
        .name("terminal-input".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                if tx.blocking_send(line).is_err() {
                    break;
                }
            }
        })?;
    while let Some(line) = rx.recv().await {
        turn(room, line?).await?;
    }
    Ok(())
}

pub(super) async fn turn(room: &Conversation, line: String) -> Result<(), ChannelError> {
    if line.trim().is_empty() {
        return Ok(());
    }
    let turn = room.start(line, Arc::new(ReplyTiming::new())).await?;
    tokio::try_join!(
        room.answer(&turn.handle),
        turn.text.try_for_each(|_| std::future::ready(Ok(())))
    )?;
    Ok(())
}
