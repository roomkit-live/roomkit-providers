//! Play decoded synthesis at the physical device rate, with bounded buffering.
use super::{Media, speaker::Speaker};
use bytes::Bytes;
use futures_util::{TryStreamExt, stream::BoxStream};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, VoiceSession, pipeline::PcmRateConverter},
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::sleep};

pub(super) struct Owner {
    token: Arc<()>,
    _stop: oneshot::Sender<()>,
}

impl Owner {
    pub(super) fn matches(&self, token: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.token, token)
    }
}

struct Playback<'a> {
    token: Arc<()>,
    media: &'a Media,
    session: &'a VoiceSession,
    complete: bool,
}

impl Drop for Playback<'_> {
    fn drop(&mut self) {
        self.media.with_speaker(self.session, |speaker| {
            // An interrupt invalidates this stream. Its successor owns its queue.
            if speaker
                .stream
                .as_ref()
                .is_some_and(|owner| owner.matches(&self.token))
            {
                if self.complete {
                    speaker.stream.take();
                } else {
                    speaker.interrupt();
                }
            }
        });
    }
}

pub(super) async fn play(
    media: &Media,
    session: &VoiceSession,
    chunks: BoxStream<'_, Result<AudioChunk, ChannelError>>,
) -> Result<(), ChannelError> {
    let (stop, mut interrupted) = oneshot::channel();
    let token = Arc::new(());
    if !media.with_speaker(session, |speaker| {
        if speaker.stream.is_some() || speaker.buffered() != 0 {
            return false;
        }
        speaker.stream = Some(Owner {
            token: Arc::clone(&token),
            _stop: stop,
        });
        true
    }) {
        return Err("local session is unavailable or already playing a stream".into());
    }
    let mut playback = Playback {
        token,
        media,
        session,
        complete: false,
    };
    let mut failure = media.failures();
    let result = tokio::select! {
        biased;
        _ = &mut interrupted => { playback.complete = true; return Ok(()); },
        _ = failure.wait_for(|failed| *failed) => Err("local speaker disconnected".into()),
        result = playback.pump(chunks) => result,
    };
    playback.complete = result.is_ok();
    result
}

impl Playback<'_> {
    async fn pump(
        &self,
        mut chunks: BoxStream<'_, Result<AudioChunk, ChannelError>>,
    ) -> Result<(), ChannelError> {
        let Some(first) = chunks.try_next().await? else {
            return Ok(());
        };
        let rate = first.sample_rate;
        let mut converter = PcmRateConverter::new(rate, self.media.output_rate)?;
        let mut carry = None;
        let mut next = Some(first);
        while let Some(chunk) = next {
            if chunk.channels != 1 || chunk.format != "pcm_s16le" || chunk.sample_rate != rate {
                return Err(
                    "local playback requires mono PCM16 at a consistent sample rate".into(),
                );
            }
            let data = aligned(chunk.data, &mut carry);
            self.write(converter.push(data)?).await?;
            next = chunks.try_next().await?;
        }
        if carry.is_some() {
            return Err("synthesis ended with an incomplete PCM16 sample".into());
        }
        self.write(converter.flush()).await?;
        self.media.with_speaker(self.session, |s| {
            if s.stream.as_ref().is_some_and(|o| o.matches(&self.token)) {
                Speaker::end(s);
            }
        });
        while self.media.with_speaker(self.session, |s| s.buffered()) > 0 {
            sleep(Duration::from_millis(5)).await;
        }
        Ok(())
    }

    async fn write(&self, mut bytes: Bytes) -> Result<(), ChannelError> {
        let block = (self.media.output_rate as usize / 50).max(1) * 2;
        while !bytes.is_empty() {
            if self.media.with_speaker(self.session, |s| s.buffered())
                > self.media.output_rate as usize / 4
            {
                sleep(Duration::from_millis(5)).await;
                continue;
            }
            let count = block.min(bytes.len());
            let dropped = self.media.append_owned(
                self.session,
                bytes.get(..count).unwrap_or_default(),
                Some(&self.token),
            )?;
            let _written = bytes.split_to(count - dropped);
            if dropped > 0 {
                sleep(Duration::from_millis(5)).await;
            }
        }
        Ok(())
    }
}

fn aligned(mut data: Bytes, carry: &mut Option<u8>) -> Bytes {
    if let Some(previous) = carry.take() {
        let mut joined = Vec::with_capacity(data.len() + 1);
        joined.push(previous);
        joined.extend_from_slice(&data);
        data = joined.into();
    }
    let whole = data.split_to(data.len() / 2 * 2);
    *carry = data.first().copied();
    whole
}
