//! Keep socket reads, ordered commands and reconnects in a single loop.
use super::Command;
use crate::realtime::{
    Event, Protocol, Result, Socket,
    recovery::{Deferred, Recovery},
    send,
};
use futures_util::{SinkExt, StreamExt};
use roomkit::voice::{VoiceSession, VoiceSessionState};
use std::{collections::VecDeque, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

// Apply backpressure before reading another frame. A callback can still write
// a tool result or stop the session while the event queue is full.
pub(super) async fn converse<P: Protocol>(
    socket: &mut Socket,
    session: &VoiceSession,
    commands: &mut mpsc::Receiver<Command<P::Action>>,
    callbacks: &mpsc::Sender<Event>,
    protocol: &mut P,
    pending: &mut VecDeque<Event>,
) -> Result<()> {
    let mut recovery = Recovery::default();
    let mut silence = protocol.silence().map(|(period, frame)| {
        let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        (timer, frame)
    });
    loop {
        let connected = !recovery.under_way();
        // Why the socket is lost, with the vendor's close code.
        let lost: Option<(Option<u16>, roomkit::ChannelError)> = tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()); };
                if connected {
                    if let Some((timer, _)) = &mut silence && P::is_audio(&command.action) {
                        timer.reset();
                    }
                    let result = protocol.write(socket, command.action).await;
                    let failed = result.is_err();
                    let _sent = command.result.send(result);
                    failed.then(|| (None, "realtime WebSocket write failed".into()))
                } else {
                    let audio = P::is_audio(&command.action);
                    recovery.defer(command.action, command.result, audio);
                    None
                }
            }
            frame = async {
                if let Some((timer, frame)) = &mut silence {
                    timer.tick().await;
                    frame
                } else {
                    std::future::pending().await
                }
            }, if connected && silence.is_some() => {
                send(socket, frame).await.err().map(|error| (None, error))
            }
            slot = callbacks.reserve(), if !pending.is_empty() => {
                if let Some(event) = pending.pop_front() {
                    slot?.send(event);
                }
                None
            }
            opened = recovery.opened(), if !connected => {
                match opened {
                    Ok(next) => {
                        *socket = next;
                        if let Some((timer, _)) = &mut silence {
                            timer.reset();
                        }
                        session.set_state(VoiceSessionState::Active)?;
                        resend(socket, protocol, &mut recovery.deferred)
                            .await
                            .err()
                            .map(|error| (None, error))
                    }
                    Err(error) => {
                        // The previous socket was cut before this attempt. A failed
                        // handshake has no new turn or tools to cancel.
                        recovery.begin(protocol, None, error)?;
                        None
                    }
                }
            }
            events = protocol.background(), if connected && pending.is_empty() => {
                pending.extend(events);
                None
            }
            message = socket.next(), if connected && pending.is_empty() => {
                let closed = || "upstream closed the realtime session".into();
                match message {
                    Some(Ok(Message::Close(frame))) => {
                        let _flushed = socket.flush().await;
                        Some((frame.map(|frame| frame.code.into()), closed()))
                    }
                    None => Some((None, closed())),
                    Some(Err(error)) => Some((None, error.into())),
                    Some(Ok(message)) => {
                        let events = protocol.receive(session, message).inspect_err(|_| {
                            // Protocol errors end the session without a reconnect.
                            pending.extend(protocol.cut());
                        })?;
                        pending.extend(events);
                        if !pending.is_empty() {
                            recovery.succeeded();
                        }
                        protocol.leaving().then(|| (None, closed()))
                    }
                }
            }
        };
        if let Some((code, cause)) = lost {
            pending.extend(protocol.cut());
            recovery.begin(protocol, code, cause)?;
            session.set_state(VoiceSessionState::Connecting)?;
            if connected {
                let _closed =
                    tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
            }
        }
    }
}

/// Writes what waited for the socket, in the order it came.
async fn resend<P: Protocol>(
    socket: &mut Socket,
    protocol: &mut P,
    deferred: &mut VecDeque<Deferred<P::Action>>,
) -> Result<()> {
    while let Some(Deferred(action, caller)) = deferred.pop_front() {
        let result = protocol.write(socket, action).await;
        let failed = result.is_err();
        if let Some(caller) = caller {
            let _sent = caller.send(result);
        }
        if failed {
            return Err("realtime WebSocket write failed".into());
        }
    }
    Ok(())
}
