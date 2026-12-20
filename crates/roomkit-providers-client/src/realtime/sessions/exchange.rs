//! Keep socket reads, ordered commands and reconnects in a single loop.
use super::Command;
use crate::realtime::{
    Event, Incoming, Protocol, Result, Transport,
    recovery::{Deferred, Recovery},
};
use roomkit::voice::{VoiceSession, VoiceSessionState};
use std::{collections::VecDeque, time::Duration};
use tokio::sync::mpsc;
use tokio::time::{Instant, Interval, timeout_at};

// When delivery stalls, even a remote close frame can be stuck behind
// unread audio. Limit the wait for a free slot, not the duration of a tool.
const CALLBACK_STALL: Duration = Duration::from_secs(20);

async fn at_deadline<A>(scheduled: Option<(Instant, A)>) -> A {
    if let Some((deadline, action)) = scheduled {
        tokio::time::sleep_until(deadline).await;
        action
    } else {
        std::future::pending().await
    }
}

// Apply backpressure before reading another frame. A callback can still write
// a tool result or stop the session while the event queue is full.
pub(super) async fn converse<S: Transport, P: Protocol<S>>(
    socket: &mut S,
    session: &VoiceSession,
    commands: &mut mpsc::Receiver<Command<P::Action>>,
    callbacks: &mpsc::Sender<Event>,
    protocol: &mut P,
    pending: &mut VecDeque<Event>,
) -> Result<()> {
    let mut recovery = Recovery::default();
    let mut delivery_deadline = None;
    let mut silence = protocol.silence().map(|(period, frame)| {
        let mut timer = tokio::time::interval_at(Instant::now() + period, period);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        (timer, frame)
    });
    loop {
        let connected = !recovery.under_way();
        // Why the socket is lost, with the vendor's close code.
        let lost: Option<(Option<u16>, roomkit::ChannelError)> = tokio::select! {
            action = at_deadline(protocol.scheduled()), if connected => {
                protocol.write(socket, action).await.err().map(|error| (None, error))
            }
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()); };
                let timer = silence.as_mut().map(|(timer, _)| timer);
                command_on_socket(socket, protocol, &mut recovery, timer, command).await
                    .err().map(|error| (None, error))
            }
            frame = async {
                if let Some((timer, frame)) = &mut silence {
                    timer.tick().await;
                    frame
                } else {
                    std::future::pending().await
                }
            }, if connected && silence.is_some() => {
                socket.send_json(frame).await.err().map(|error| (None, error))
            }
            slot = async {
                // Commands and keepalives must not restart the deadline.
                let until = delivery_deadline.get_or_insert_with(|| Instant::now() + CALLBACK_STALL);
                timeout_at(*until, callbacks.reserve()).await
            }, if !pending.is_empty() => {
                let Ok(slot) = slot else {
                    if connected {
                        pending.extend(protocol.cut());
                    }
                    return Err("realtime callback queue stalled".into());
                };
                delivery_deadline = None;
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
                        resend(socket, protocol, &mut recovery).await.err().map(|err| (None, err))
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
            message = socket.read(), if connected && pending.is_empty() => {
                let closed = || "upstream closed the realtime session".into();
                match message {
                    Ok(Incoming::Closed(code)) => {
                        socket.acknowledge_close().await;
                        Some((code, closed()))
                    }
                    Err(error) => Some((None, error)),
                    Ok(Incoming::Frame(message)) => {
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
                let _closed = tokio::time::timeout(Duration::from_secs(1), socket.shutdown()).await;
            }
        }
    }
}

/// A live command resets the microphone timer. During recovery its reply
/// travels with the command until the replacement socket is ready.
async fn command_on_socket<S: Transport, P: Protocol<S>>(
    socket: &mut S,
    protocol: &mut P,
    recovery: &mut Recovery<P::Action, S>,
    timer: Option<&mut Interval>,
    command: Command<P::Action>,
) -> Result<()> {
    let audio = P::is_audio(&command.action);
    if recovery.under_way() {
        recovery.defer(command.action, command.result, audio);
        return Ok(());
    }
    if let Some(timer) = timer
        && audio
    {
        timer.reset();
    }
    write_action(
        socket,
        protocol,
        Deferred(command.action, Some(command.result)),
    )
    .await
}

async fn write_action<S: Transport, P: Protocol<S>>(
    socket: &mut S,
    protocol: &mut P,
    Deferred(action, caller): Deferred<P::Action>,
) -> Result<()> {
    let result = protocol.write(socket, action).await;
    let failed = result.is_err();
    if let Some(caller) = caller {
        let _sent = caller.send(result);
    }
    if failed {
        return Err("realtime transport write failed".into());
    }
    Ok(())
}

/// Writes what waited for the socket, in the order it came.
async fn resend<S: Transport, P: Protocol<S>>(
    socket: &mut S,
    protocol: &mut P,
    recovery: &mut Recovery<P::Action, S>,
) -> Result<()> {
    while let Some(action) = recovery.pop_front() {
        write_action(socket, protocol, action).await?;
    }
    Ok(())
}
