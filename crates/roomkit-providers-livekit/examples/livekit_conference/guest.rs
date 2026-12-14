//! A test client publishes a WAV instead of opening a microphone.
use futures_util::StreamExt;
use livekit::{
    prelude::{
        LocalAudioTrack, LocalTrack, RemoteTrack, Room, RoomEvent, RoomOptions,
        TrackPublishOptions, TrackSid, TrackSource,
    },
    webrtc::{
        audio_frame::AudioFrame,
        audio_source::{AudioSourceOptions, RtcAudioSource, native::NativeAudioSource},
        audio_stream::native::NativeAudioStream,
    },
};
use roomkit::{ChannelError, ConferenceAccess};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

pub(super) struct Guest {
    room: Room,
    events: UnboundedReceiver<RoomEvent>,
    source: NativeAudioSource,
    pub(super) sid: TrackSid,
}

impl Guest {
    pub(super) async fn join(access: ConferenceAccess) -> Result<Self, ChannelError> {
        let (room, events) = Room::connect(&access.url, &access.token, RoomOptions::default())
            .await
            .map_err(|_| "Could not connect test participant")?;
        let source = NativeAudioSource::new(AudioSourceOptions::default(), 16_000, 1, 100);
        let microphone =
            LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(source.clone()));
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            ..Default::default()
        };
        let publication = room
            .local_participant()
            .publish_track(LocalTrack::Audio(microphone), options)
            .await?;
        Ok(Self {
            room,
            events,
            source,
            sid: publication.sid(),
        })
    }

    pub(super) async fn say(&self, wav: &str) -> Result<(), ChannelError> {
        let mut file = hound::WavReader::open(wav)?;
        let spec = file.spec();
        if spec.channels != 1
            || spec.bits_per_sample != 16
            || spec.sample_rate != 16_000
            || file.duration() > 16_000 * 20
        {
            return Err("Supply a mono PCM16 WAV at 16 kHz of at most 20 seconds".into());
        }
        let mut pcm = file.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
        // Leave time for subscription and for the energy VAD to see the end.
        pcm.resize(pcm.len().next_multiple_of(160) + 16_000, 0);
        let silence = [0_i16; 160];
        for data in std::iter::repeat_n(silence.as_slice(), 30)
            .chain(pcm.as_chunks::<160>().0.iter().map(<[_; 160]>::as_slice))
        {
            self.source
                .capture_frame(&AudioFrame {
                    data: data.into(),
                    sample_rate: 16_000,
                    num_channels: 1,
                    samples_per_channel: 160,
                })
                .await?;
        }
        Ok(())
    }

    pub(super) async fn hear_bot(&mut self) -> Result<NativeAudioStream, ChannelError> {
        while let Some(event) = self.events.recv().await {
            if let RoomEvent::TrackSubscribed {
                participant,
                track: RemoteTrack::Audio(a),
                ..
            } = event
                && participant.identity().as_str() == "roomkit"
            {
                let mut stream = NativeAudioStream::new(a.rtc_track(), 16_000, 1);
                while let Some(frame) = stream.next().await {
                    if frame.data.iter().any(|sample| sample.unsigned_abs() > 250) {
                        return Ok(stream);
                    }
                }
            }
        }
        Err("Bot microphone unavailable".into())
    }

    pub(super) async fn withdraw(&self) -> Result<(), ChannelError> {
        self.room
            .local_participant()
            .unpublish_track(&self.sid)
            .await?;
        Ok(())
    }

    pub(super) async fn leave(self) -> Result<(), ChannelError> {
        self.room.close().await?;
        Ok(())
    }
}

pub(super) async fn verify_silence(mut stream: NativeAudioStream) -> Result<(), ChannelError> {
    // Give in-flight packets and the jitter buffer time to drain.
    let mut quiet = 0;
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(frame) = stream.next().await {
            if frame.data.iter().any(|sample| sample.unsigned_abs() > 250) {
                quiet = 0;
            } else {
                quiet += frame.samples_per_channel;
            }
            if quiet >= 8_000 {
                return Ok::<(), ChannelError>(());
            }
        }
        Err("Bot track disappeared during interruption".into())
    })
    .await
    .map_err(|_| "Bot was still audible after interruption")?
}
