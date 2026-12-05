//! Replay a local French utterance over a greeting without opening audio devices.
use super::*;
use futures_util::TryStreamExt;
use roomkit::{
    HookOptions, HookTrigger,
    model::{HookResult, RoomContext, hook::AllowOptions},
    voice::{
        TranscriptionEvent, VoiceAudio, VoiceFuture,
        pipeline::{AudioPipelineConfig, EnergyVadProvider, VadProvider},
    },
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::{Notify, mpsc};

#[derive(Default)]
struct HeldOutput {
    started: Notify,
    interrupted: Notify,
    playing: AtomicBool,
}
impl VoiceBackend for HeldOutput {
    fn name(&self) -> &'static str {
        "HeldOutput"
    }
    fn feeds_aec_reference(&self) -> bool {
        true
    }
    fn is_playing(&self, _: &VoiceSession) -> bool {
        self.playing.load(Ordering::Relaxed)
    }
    fn send_audio<'a>(&'a self, _: &'a VoiceSession, audio: VoiceAudio<'a>) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let VoiceAudio::Stream(mut chunks) = audio {
                while chunks.try_next().await?.is_some() {}
                self.playing.store(true, Ordering::Relaxed);
                self.started.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }
    fn interrupt(&self, _: &VoiceSession) {
        if self.playing.swap(false, Ordering::Relaxed) {
            self.interrupted.notify_one();
        }
    }
    fn disconnect<'a>(&'a self, _: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
#[ignore = "requires the selected local model, SHERPA_STT_TEST_PCM and SHERPA_STT_EXPECTED"]
async fn caller_interrupts_greeting_and_finishes_in_both_vad_modes() -> Result<(), ChannelError> {
    let speech = std::fs::read(env::var("SHERPA_STT_TEST_PCM")?)?;
    let expected = env::var("SHERPA_STT_EXPECTED")?;
    let selected = vad::selected()?.unwrap_or_else(|| Arc::new(EnergyVadProvider::default()));
    for local_vad in [None, Some(selected)] {
        tokio::time::timeout(
            Duration::from_secs(25),
            replay(super::super::sherpa::open()?, &speech, &expected, local_vad),
        )
        .await??;
    }
    Ok(())
}

async fn replay(
    stt: Arc<dyn SttProvider>,
    speech: &[u8],
    expected: &str,
    local_vad: Option<Arc<dyn VadProvider>>,
) -> Result<(), ChannelError> {
    let (tts, writer) = peers::serve(Vendor::GradiumTts(Some("Hello there."))).await?;
    let speaker = Arc::new(HeldOutput::default());
    let id = ChannelId::new("voice")?;
    let vad_name = local_vad
        .as_ref()
        .map_or("provider", |v| v.name())
        .to_owned();
    let voice = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            pipeline: local_vad.map(|vad| AudioPipelineConfig {
                vad: Some(vad),
                ..Default::default()
            }),
            stt: Some(stt),
            tts: Some(synthesis(true, tts)?),
            backend: Some(Arc::<HeldOutput>::clone(&speaker)),
            ..Default::default()
        },
    )?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let (tx, mut words) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::OnTranscription,
        move |e: TranscriptionEvent, _: RoomContext| {
            tx.send(e.text).unwrap();
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions::default(),
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let binding = kit
        .attach_channel(&room, &id, AttachChannelOptions::default())
        .await?;
    let session = Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        ParticipantId::new("caller")?,
        id,
        VoiceSessionOptions::default(),
    ));
    let input = voice.bind_session(Arc::clone(&session), &room, binding)?;
    let caller = async {
        tokio::time::timeout(Duration::from_secs(4), speaker.started.notified())
            .await
            .map_err(|_| "greeting never started")?;
        for block in speech.chunks(640) {
            input
                .feed_audio(AudioChunk::new(Bytes::copy_from_slice(block)))
                .await?;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::timeout(Duration::from_secs(3), speaker.interrupted.notified())
            .await
            .map_err(|_| format!("no barge-in with vad={vad_name}"))?;
        for _ in 0..150 {
            input
                .feed_audio(AudioChunk::new(Bytes::from_static(&[0; 640])))
                .await?;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), words.recv())
                .await
                .map_err(|_| format!("no final with vad={vad_name}"))?
                .unwrap()
                .to_lowercase(),
            expected.to_lowercase()
        );
        input.finish_input();
        input.wait().await
    };
    tokio::try_join!(voice.say(&session, "Hello there.", None), caller)?;
    writer.await??;
    kit.close().await?;
    Ok(())
}
