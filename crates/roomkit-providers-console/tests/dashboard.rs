//! Observe real channel events without accessing an audio device.
use futures_util::{StreamExt, stream::BoxStream};
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, HasHooksOptions, HookTrigger, RoomKit,
    RoomKitOptions, VoiceChannel, VoiceChannelOptions, framework_aware,
    model::{AudioContent, ChannelId, ParticipantId},
    voice::{
        AudioChunk, TtsContext, TtsProvider, VoiceAudio, VoiceBackend, VoiceFuture, VoiceSession,
        VoiceSessionOptions,
    },
};
use roomkit_providers_console::RoomKitConsole;
use std::{sync::Arc, time::Duration};

struct Audio;
impl TtsProvider for Audio {
    fn synthesize<'a>(&'a self, _: &'a str, _: Option<&'a str>) -> VoiceFuture<'a, AudioContent> {
        Box::pin(async { Err("expected streaming synthesis".into()) })
    }
    fn synthesize_stream<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        futures_util::stream::iter([Ok(AudioChunk::new(vec![0; 320].into()))]).boxed()
    }
}
impl VoiceBackend for Audio {
    fn name(&self) -> &'static str {
        "test"
    }
    fn disconnect<'a>(&'a self, _: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn send_audio<'a>(&'a self, _: &'a VoiceSession, audio: VoiceAudio<'a>) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let VoiceAudio::Stream(mut stream) = audio {
                while let Some(chunk) = stream.next().await {
                    drop(chunk?);
                }
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn actual_speech_is_isolated_and_observers_detach_independently() -> Result<(), ChannelError>
{
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("voice")?;
    let voice = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            tts: Some(Arc::new(Audio)),
            backend: Some(Arc::new(Audio)),
            ..VoiceChannelOptions::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let binding = kit
        .attach_channel(&room, &id, AttachChannelOptions::default())
        .await?;
    let call = Arc::new(VoiceSession::new(
        "call".into(),
        room.clone(),
        ParticipantId::new("caller")?,
        id.clone(),
        VoiceSessionOptions::default(),
    ));
    voice.bind_session(Arc::clone(&call), &room, binding)?;
    let other = RoomKitConsole::new(
        &kit,
        kit.create_room(CreateRoomOptions::default()).await?.id,
    )
    .await?;
    let owner = RoomKitConsole::new(&kit, room.clone()).await?;
    let attached = || {
        kit.hook_engine().has_hooks(HasHooksOptions {
            trigger: Some(HookTrigger::BeforeTts),
        })
    };
    assert!(attached());
    voice.say(&call, "hello\x1b[31m", None).await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !owner.snapshot(80, 20).contains("hello") {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!owner.snapshot(80, 20).contains('\x1b'));
    assert!(!other.snapshot(80, 20).contains("hello"));
    assert!(!format!("{owner:?}").contains("hello"));
    voice.unbind_session(&call);
    assert!(roomkit::ConversationStore::delete_room(kit.store(), &room).await?);
    kit.create_room(CreateRoomOptions {
        room_id: Some(room.clone()),
        ..CreateRoomOptions::default()
    })
    .await?;
    let fresh = RoomKitConsole::new(&kit, room.clone()).await?;
    let binding = kit
        .attach_channel(&room, &id, AttachChannelOptions::default())
        .await?;
    let next = Arc::new(VoiceSession::new(
        "new".into(),
        room.clone(),
        ParticipantId::new("next")?,
        id,
        VoiceSessionOptions::default(),
    ));
    voice.bind_session(Arc::clone(&next), &room, binding)?;
    voice.say(&next, "replacement", None).await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !fresh.snapshot(80, 20).contains("replacement") {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    assert!(!owner.snapshot(80, 20).contains("replacement"));
    drop(fresh);
    drop(owner);
    assert!(attached());
    drop(other);
    assert!(!attached());
    Ok(())
}
