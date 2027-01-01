use super::{Transport, lock};
use bytes::BytesMut;
use futures_util::StreamExt;
use roomkit::{ChannelError, voice::VoiceAudio};
use std::sync::Mutex;
use tokio::sync::watch;

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Playing(watch::Sender<()>),
    Closed,
}

#[derive(Default)]
pub(super) struct Playback(Mutex<State>);

// Each stream owns a receiver. Replacing or closing a stream drops the
// sender, so even an input stream blocked on its next chunk will wake up.
struct Playing<'a> {
    playback: &'a Playback,
    cancelled: watch::Receiver<()>,
}

impl Drop for Playing<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.playback.0);
        if let State::Playing(active) = &*state
            && self.cancelled.same_channel(&active.subscribe())
        {
            *state = State::Idle;
        }
    }
}

impl Playback {
    pub(super) fn active(&self) -> bool {
        matches!(*lock(&self.0), State::Playing(_))
    }

    pub(super) fn cancel(&self) -> bool {
        let mut state = lock(&self.0);
        if matches!(*state, State::Playing(_)) {
            *state = State::Idle;
            true
        } else {
            false
        }
    }

    pub(super) fn close(&self) {
        *lock(&self.0) = State::Closed;
    }

    pub(super) async fn send(
        &self,
        transport: &Transport,
        audio: VoiceAudio<'_>,
    ) -> Result<(), ChannelError> {
        let (sender, cancelled) = watch::channel(());
        {
            let mut state = lock(&self.0);
            if matches!(*state, State::Closed) {
                return Err("RTP session has ended".into());
            }
            *state = State::Playing(sender);
        }
        let mut playing = Playing {
            playback: self,
            cancelled,
        };
        tokio::select! {
            biased;
            _ = playing.cancelled.changed() => Ok(()),
            result = frames(transport, audio) => result,
        }
    }
}

async fn frames(transport: &Transport, audio: VoiceAudio<'_>) -> Result<(), ChannelError> {
    let size = transport.frame_bytes();
    let mut clock = transport.paced().then(|| {
        let mut clock = tokio::time::interval(std::time::Duration::from_millis(20));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        clock
    });
    let mut send = async |data: &[u8]| -> Result<(), ChannelError> {
        if let Some(clock) = &mut clock {
            clock.tick().await;
        }
        transport.audio(data)
    };
    match audio {
        VoiceAudio::Bytes(data) => {
            for frame in data.chunks(size) {
                send(frame).await?;
                tokio::task::yield_now().await;
            }
        }
        VoiceAudio::Stream(mut stream) => {
            let mut buf = BytesMut::with_capacity(size);
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                if chunk.data.is_empty() {
                    tokio::task::yield_now().await;
                }
                let mut bytes = chunk.data.as_ref();
                while !bytes.is_empty() {
                    let (part, tail) = bytes.split_at(bytes.len().min(size - buf.len()));
                    buf.extend_from_slice(part);
                    bytes = tail;
                    if buf.len() == size {
                        send(&buf).await?;
                        buf.clear();
                        tokio::task::yield_now().await;
                    }
                }
            }
            if !buf.is_empty() {
                buf.resize(size, 0);
                send(&buf).await?;
            }
        }
    }
    Ok(())
}
