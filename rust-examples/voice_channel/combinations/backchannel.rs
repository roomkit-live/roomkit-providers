//! Replay an acknowledgement followed by an interruption against the selected STT.
use super::*;
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    HookOptions, HookTrigger,
    model::{AudioContent, RoomContext},
    voice::{BackchannelEvent, TtsContext, VoiceFuture},
};
use std::time::Duration;
use tokio::sync::mpsc;

struct HeldReply;
impl TtsProvider for HeldReply {
    fn synthesize<'a>(&'a self, _: &'a str, _: Option<&'a str>) -> VoiceFuture<'a, AudioContent> {
        unreachable!()
    }
    fn synthesize_stream<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        stream::once(async { Ok(AudioChunk::new(Bytes::from_static(&[1, 0]))) })
            .chain(stream::pending())
            .boxed()
    }
}

async fn feed(input: &VoiceChannelSession, path: &str) -> Result<(), ChannelError> {
    let mut pcm = std::fs::read(path)?;
    // Feed silence past the continuous recognizer’s endpoint before starting the next recording.
    pcm.extend(vec![0; 64_000]);
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    for block in pcm.chunks(640) {
        clock.tick().await;
        input
            .feed_audio(AudioChunk::new(Bytes::copy_from_slice(block)))
            .await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires VOICE_BACKCHANNEL=phrases, the selected STT and two PCM16 mono 16 kHz recordings and BACKCHANNEL_EXPECTED_TEXT"]
async fn recorded_backchannel_preserves_the_reply_until_the_caller_interrupts()
-> Result<(), ChannelError> {
    let ack = env::var("BACKCHANNEL_ACK_PCM")?;
    let cut = env::var("BACKCHANNEL_CUT_PCM")?;
    let expected = env::var("BACKCHANNEL_EXPECTED_TEXT")?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let speaker = Arc::new(MockRealtimeTransport::new());
    if env::var("VOICE_BACKCHANNEL").as_deref() != Ok("phrases") {
        return Err("set VOICE_BACKCHANNEL=phrases for this replay".into());
    }
    let options = VoiceChannelOptions {
        backend: Some(Arc::<MockRealtimeTransport>::clone(&speaker)),
        stt: Some(speech::recognizer()?),
        tts: Some(Arc::new(HeldReply)),
        pipeline: speech::pipeline(false)?,
        ..Default::default()
    };
    let voice_id = ChannelId::new("voice")?;
    let channel = VoiceChannel::new(voice_id.clone(), options)?;
    kit.register_channel(framework_aware(channel.clone()))?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let binding = kit
        .attach_channel(&room, &voice_id, AttachChannelOptions::default())
        .await?;
    let session = headset_session(&kit, &room, voice_id).await?;
    let input = channel.bind_session(Arc::clone(&session), &room, binding)?;
    let (report, mut reports) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::OnBackchannel,
        move |event: BackchannelEvent, _: RoomContext| {
            drop(report.send(event.text));
            async {}
        },
        HookOptions {
            execution: roomkit::HookExecution::Async,
            ..Default::default()
        },
    )?;
    let ended = std::sync::atomic::AtomicBool::new(false);
    let played = async {
        channel.say(&session, "A story", None).await?;
        ended.store(true, std::sync::atomic::Ordering::Release);
        Ok::<_, ChannelError>(())
    };
    let caller = async {
        while speaker.sent_audio().is_empty() {
            tokio::task::yield_now().await;
        }
        feed(&input, &ack).await?;
        let recognized = tokio::time::timeout(Duration::from_secs(8), reports.recv())
            .await
            .map_err(|_| "STT did not report an acknowledgement during playback")?
            .ok_or("missing acknowledgement")?;
        println!("Acknowledgement: {recognized}");
        assert!(!ended.load(std::sync::atomic::Ordering::Acquire));
        feed(&input, &cut).await?;
        input.finish_input();
        input.wait().await
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::try_join!(played, caller)
    })
    .await??;
    let timeline = kit
        .get_timeline(&room, roomkit::GetTimelineOptions::default())
        .await?;
    let turns: Vec<_> = timeline
        .iter()
        .filter_map(|e| {
            if let roomkit::model::EventContent::Text(t) = &e.content {
                Some(&t.body)
            } else {
                None
            }
        })
        .collect();
    println!("Caller turns: {turns:?}");
    assert_eq!(turns.len(), 1);
    let words = |line: &str| {
        line.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    assert_eq!(words(turns[0]), words(&expected));
    kit.close().await?;
    Ok(())
}
