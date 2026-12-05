//! The reminder uses the real room and deterministic streaming PCM on a test output.
use super::*;
use futures_util::{FutureExt, StreamExt, TryStreamExt, stream::BoxStream};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, GetTimelineOptions, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{AudioContent, EventContent, ParticipantId, RoomId},
    voice::{
        AudioChunk, AudioFrame, AudioFrameOptions, TtsContext, TtsProvider, VoiceFuture,
        VoiceSessionOptions,
    },
};
use roomkit_ai::{AiChannel, AiChannelOptions, MockAiProvider, MockAiProviderOptions};
use roomkit_realtime::MockRealtimeTransport;

const GREETING: &str = "Welcome.";
const POEM: &str = "The stars are bright tonight.";
const TEA: &str = "Your tea is ready.";
const SAMPLE_PERIOD: Duration = Duration::from_millis(10);

fn pcm(text: &str) -> Vec<u8> {
    text.bytes()
        .flat_map(|b| i16::from(b).to_le_bytes())
        .collect()
}

struct Speech;
impl TtsProvider for Speech {
    fn synthesize<'a>(&'a self, _: &'a str, _: Option<&'a str>) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async { Err("expected streaming synthesis".into()) })
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        futures_util::stream::once(async move { Ok(AudioChunk::new(pcm(text).into())) }).boxed()
    }
    fn supports_streaming_input(&self) -> bool {
        true
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        text.map_ok(|piece| {
            let samples = piece.into_bytes().into_iter();
            futures_util::stream::iter(samples).then(|b| async move {
                tokio::time::sleep(SAMPLE_PERIOD).await;
                Ok(AudioChunk::new(i16::from(b).to_le_bytes().to_vec().into()))
            })
        })
        .try_flatten()
        .boxed()
    }
}

fn caller(voice: &ChannelId, room: &RoomId) -> Result<Arc<VoiceSession>, ChannelError> {
    Ok(Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        ParticipantId::new("caller")?,
        voice.clone(),
        VoiceSessionOptions::default(),
    )))
}

#[test]
fn a_silent_device_block_can_report_samples_rendered_since_a_missed_notification()
-> Result<(), ChannelError> {
    let session = caller(&ChannelId::new("voice")?, &RoomId::new("room")?)?;
    let started = Arc::new(Notify::new());
    let greeting_samples = 2400;
    let callback = notify_when_playing(Arc::clone(&started), greeting_samples);
    let mut frame = AudioFrame::new(vec![0, 0].into(), AudioFrameOptions::default())?;
    frame.metadata.insert("played_bytes".into(), 0.into());
    frame
        .metadata
        .insert("rendered_samples".into(), greeting_samples.into());
    callback(Arc::clone(&session), &frame);
    assert!(started.notified().now_or_never().is_none());
    frame
        .metadata
        .insert("rendered_samples".into(), (greeting_samples + 1).into());
    callback(session, &frame);
    assert!(started.notified().now_or_never().is_some());
    Ok(())
}

struct Call {
    kit: RoomKit,
    voice: VoiceChannel,
    assistant: ChannelId,
    session: Arc<VoiceSession>,
    speaker: Arc<MockRealtimeTransport>,
}
impl Call {
    async fn open() -> Result<Self, ChannelError> {
        let kit = RoomKit::new(RoomKitOptions::default());
        let voice = ChannelId::new("voice")?;
        let assistant = ChannelId::new("claude")?;
        let room = kit.create_room(CreateRoomOptions::default()).await?.id;
        let speaker = Arc::new(MockRealtimeTransport::new());
        let channel = VoiceChannel::new(
            voice.clone(),
            VoiceChannelOptions {
                tts: Some(Arc::new(Speech)),
                backend: Some(Arc::<MockRealtimeTransport>::clone(&speaker)),
                ..Default::default()
            },
        )?;
        kit.register_channel(framework_aware(channel.clone()))?;
        let model = MockAiProvider::new(MockAiProviderOptions {
            responses: vec![POEM.into(), TEA.into()],
            streaming: true,
            ..Default::default()
        });
        kit.register_channel(AiChannel::new(
            assistant.clone(),
            model,
            AiChannelOptions::default(),
        )?)?;
        kit.attach_channel(&room, &assistant, AttachChannelOptions::default())
            .await?;
        let binding = kit
            .attach_channel(&room, &voice, AttachChannelOptions::default())
            .await?;
        let session = caller(&voice, &room)?;
        channel.bind_session(Arc::clone(&session), &room, binding)?;
        Ok(Self {
            kit,
            voice: channel,
            assistant,
            session,
            speaker,
        })
    }

    fn heard(&self) -> Vec<u8> {
        self.speaker
            .sent_audio()
            .into_iter()
            .flat_map(|(_, b)| b.to_vec())
            .collect()
    }

    async fn poem(&self) -> Result<(), ChannelError> {
        let result = self
            .kit
            .deliver(
                &self.session.room_id,
                "A short poem, please.",
                DeliverOptions {
                    channel_id: Some(self.session.channel_id.clone()),
                    addressed_to: Some(vec![self.assistant.clone()]),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(result.status, DeliveryOutcomeStatus::Sent);
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn the_output_receives_both_complete_replies_and_the_call_stays_open()
-> Result<(), ChannelError> {
    let call = Call::open().await?;
    call.voice.say(&call.session, GREETING, None).await?;
    let greeting = pcm(GREETING);
    assert_eq!(call.heard(), greeting);
    let published = Notify::new();
    let stop = Notify::new();
    let run = while_listening(
        async {
            stop.notified().await;
            Ok(())
        },
        async {
            // Submit mid-poem, after the first samples reach the output.
            while call.heard().len() == greeting.len() {
                tokio::time::sleep(SAMPLE_PERIOD).await;
            }
            assert!(call.heard().len() < greeting.len() + pcm(POEM).len());
            deliver(&call.kit, &call.session, &call.assistant).await?;
            published.notify_one();
            Ok(())
        },
    );
    tokio::pin!(run);
    let interact = async {
        call.poem().await?;
        let poem_finished = tokio::time::Instant::now();
        published.notified().await;
        let tea_playback = SAMPLE_PERIOD * u32::try_from(TEA.len())?;
        assert_eq!(
            poem_finished.elapsed(),
            Duration::from_secs(1) + tea_playback
        );
        assert_eq!(
            call.heard(),
            [greeting.as_slice(), &pcm(POEM), &pcm(TEA)].concat()
        );
        let events = call
            .kit
            .get_timeline(&call.session.room_id, GetTimelineOptions::default())
            .await?;
        let reminders: Vec<_> = events
            .iter()
            .filter(|e| matches!(&e.content, EventContent::Text(t) if t.body == MESSAGE))
            .collect();
        assert_eq!(reminders.len(), 1);
        assert_eq!(reminders[0].source.channel_id, call.session.channel_id);
        assert_eq!(
            reminders[0].addressed_to.as_deref(),
            Some(std::slice::from_ref(&call.assistant))
        );
        Ok::<_, ChannelError>(())
    };
    tokio::select! {
        ended = &mut run => panic!("conversation ended on publication: {ended:?}"),
        result = tokio::time::timeout(Duration::from_secs(5), interact) => result??,
    }
    assert!(run.as_mut().now_or_never().is_none());
    stop.notify_one();
    run.await?;
    call.kit.close().await?;
    Ok(())
}

#[tokio::test]
async fn quitting_while_waiting_for_the_first_reply_stops_the_call() -> Result<(), ChannelError> {
    while_listening(async { Ok(()) }, std::future::pending()).await
}
