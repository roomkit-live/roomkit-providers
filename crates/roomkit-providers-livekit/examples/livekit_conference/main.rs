//! Exercise conference audio on a disposable room with two real WebRTC clients.
#![expect(clippy::print_stdout, reason = "Console conference example")]
mod guest;
mod offline;
use guest::Guest;
use roomkit::{
    AttachChannelOptions, ChannelError, ConferenceBackend, ConferenceBargeIn, ConferenceChannel,
    ConferenceChannelOptions, ConferenceInterruptionConfig, ConversationStore, CreateRoomOptions,
    EnsureParticipantOptions, HookExecution, HookOptions, HookTrigger, PostOptions, RoomKit,
    RoomKitOptions,
    conference::MintAccessOptions,
    framework_aware,
    model::{ChannelId, EventContent, ParticipantId, RoomId},
    store::ListEventsOptions,
};
use roomkit_providers_livekit::{LiveKitConferenceBackend, LiveKitConfig};
use roomkit_providers_sherpa_onnx::{
    KokoroFrench, SherpaOnnxSttConfig, SherpaOnnxSttProvider, SherpaOnnxTtsProvider,
};
use std::{env, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() {
        offline::check().await?;
        println!("Offline check passed. The guest may listen and cannot publish media.");
        println!("Use --live ALICE.wav BOB.wav to run the conference check on a test server.");
        return Ok(());
    }
    let [mode, alice, bob] = args.as_slice() else {
        return Err("Expected --live ALICE.wav BOB.wav".into());
    };
    if mode != "--live" {
        return Err("Unknown option".into());
    }
    let backend = Arc::new(LiveKitConferenceBackend::new(LiveKitConfig {
        url: Some(env::var("LIVEKIT_URL")?),
        api_key: Some(env::var("LIVEKIT_API_KEY")?),
        api_secret: Some(env::var("LIVEKIT_API_SECRET")?),
        audio_sample_rate: 16_000,
        ..LiveKitConfig::default()
    })?);
    let kit = RoomKit::new(RoomKitOptions::default());
    let channel_id = ChannelId::new("meeting")?;
    let channel = ConferenceChannel::new(
        channel_id.clone(),
        Arc::<LiveKitConferenceBackend>::clone(&backend),
        media()?,
    )?;
    kit.register_channel(framework_aware(channel.clone()))?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    kit.attach_channel(&room, &channel_id, AttachChannelOptions::default())
        .await?;
    let result = timeout(Duration::from_secs(90), async {
        let guests = exercise(&kit, &channel, &channel_id, &room, alice, bob).await?;
        reconnect(&channel, &backend, &room, &guests.1).await?;
        Ok::<_, ChannelError>(guests)
    })
    .await;
    let closed = kit.close().await;
    // Only the bot should have left. Delete the dedicated room even on failure.
    let roster = backend.list_participants(&room).await;
    let deleted = backend.close_room(&room).await;
    let (a, b) = result.map_err(|_| "Conference check timed out")??;
    closed?;
    let remaining = roster?;
    if remaining.len() != 2
        || !["alice", "bob"]
            .iter()
            .all(|id| remaining.iter().any(|p| p.participant_id.as_str() == *id))
    {
        return Err("Unexpected roster after bot departure".into());
    }
    deleted?;
    println!("Both guests stayed after the bot left. Test room deleted.");
    let _closed = tokio::join!(a.leave(), b.leave());
    Ok(())
}

async fn reconnect(
    channel: &ConferenceChannel,
    backend: &LiveKitConferenceBackend,
    room: &RoomId,
    bob: &Guest,
) -> Result<(), ChannelError> {
    let bot = channel.ensure_bot(room).await?;
    let mut permissions = roomkit::ConferenceGrants::observer();
    permissions.hidden = false;
    let changed_role = roomkit::ConferenceGrants {
        moderate: true,
        ..permissions
    };
    if backend.update_bot_grants(&bot, changed_role).await.is_ok() {
        return Err("A moderator change needs a new admission".into());
    }
    backend.update_bot_grants(&bot, permissions).await?;
    let (tx, mut muted) = mpsc::unbounded_channel();
    backend.on_track_muted(Arc::new(move |_, track| {
        drop(tx.send(track.id));
        Box::pin(async { Ok(()) })
    }));
    backend.mute_track(room, bob.sid.as_str()).await?;
    if timeout(Duration::from_secs(5), muted.recv())
        .await?
        .as_deref()
        != Some(bob.sid.as_str())
    {
        return Err("Bob's mute was not reported".into());
    }
    println!("Withdrew the bot's publishing grant and muted Bob.");
    backend
        .remove_participant(room, &ParticipantId::new(bot.identity)?)
        .await?;
    lanes(channel, 0).await?;
    lanes(channel, 1).await?;
    let replacement = channel.ensure_bot(room).await?;
    if replacement.id == bot.id || !channel.active_lanes().contains_key(bob.sid.as_str()) {
        return Err("Bot did not recover the remaining microphone".into());
    }
    println!("Server removed the bot. RoomKit restored Bob's lane with a new bot session.");
    Ok(())
}

fn media() -> Result<ConferenceChannelOptions, ChannelError> {
    let stt = SherpaOnnxSttProvider::new(
        SherpaOnnxSttConfig::kroko_fr()?,
        env::var("SHERPA_STT_MODEL_DIR")?,
    )?;
    let voice = KokoroFrench::from_directory(Path::new(&env::var("KOKORO_MODEL_DIR")?));
    Ok(ConferenceChannelOptions {
        stt: Some(Arc::new(stt)),
        tts: Some(Arc::new(SherpaOnnxTtsProvider::new(voice))),
        interruption: Some(ConferenceInterruptionConfig::default()),
        speak_text_events: true,
        ..ConferenceChannelOptions::default()
    })
}

async fn join(
    kit: &RoomKit,
    channel: &ConferenceChannel,
    id: &ChannelId,
    room: &RoomId,
    name: &str,
) -> Result<Guest, ChannelError> {
    let participant = ParticipantId::new(name)?;
    kit.ensure_participant(room, id, &participant, EnsureParticipantOptions::default())
        .await?;
    let access = channel
        .mint_access(room, &participant, MintAccessOptions::default())
        .await?;
    Guest::join(access).await
}

async fn exercise(
    kit: &RoomKit,
    channel: &ConferenceChannel,
    id: &ChannelId,
    room: &RoomId,
    first: &str,
    second: &str,
) -> Result<(Guest, Guest), ChannelError> {
    let (send, mut interrupted) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::OnBargeIn,
        move |event: ConferenceBargeIn, _| {
            drop(send.send(event.participant_id));
            async {}
        },
        HookOptions {
            execution: HookExecution::Async,
            ..HookOptions::default()
        },
    )?;
    let mut alice = join(kit, channel, id, room, "alice").await?;
    let bob = join(kit, channel, id, room, "bob").await?;
    channel.ensure_bot(room).await?;
    lanes(channel, 2).await?;
    println!("Two microphone tracks attached.");
    alice.say(first).await?;
    transcript(kit, room, "alice", &alice).await?;
    bob.say(second).await?;
    transcript(kit, room, "bob", &bob).await?;

    let message = env::var("BOT_REPLY")?;
    let reply = kit.post(
        room,
        roomkit::model::TextContent::new(message),
        PostOptions::default(),
    );
    let listen = async {
        let stream = alice.hear_bot().await?;
        println!("Alice heard the bot. Bob will interrupt.");
        let check = async {
            if interrupted.recv().await.as_ref().map(ParticipantId::as_str) != Some("bob") {
                return Err("Unexpected interrupting speaker".into());
            }
            guest::verify_silence(stream).await
        };
        tokio::try_join!(bob.say(second), check)?;
        Ok::<_, ChannelError>(())
    };
    let (played, heard) = tokio::join!(reply, timeout(Duration::from_secs(30), listen));
    played?;
    heard.map_err(|_| "No audible reply or interruption")??;
    println!("Bob interrupted playback. Alice received silence.");
    alice.withdraw().await?;
    lanes(channel, 1).await?;
    if !channel.active_lanes().contains_key(&bob.sid.to_string()) {
        return Err("Wrong lane removed".into());
    }
    println!("Alice withdrew her track. Bob's lane is still active.");
    Ok((alice, bob))
}

async fn lanes(channel: &ConferenceChannel, count: usize) -> Result<(), ChannelError> {
    timeout(Duration::from_secs(10), async {
        while channel.active_lanes().len() != count {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "Unexpected microphone count".into())
}

async fn transcript(
    kit: &RoomKit,
    room: &RoomId,
    name: &str,
    guest: &Guest,
) -> Result<(), ChannelError> {
    timeout(Duration::from_secs(8), async {
        loop {
            for event in kit
                .store()
                .list_events(room, ListEventsOptions::default())
                .await?
            {
                if event
                    .metadata
                    .get("conference_track_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(guest.sid.as_str())
                    && let EventContent::Text(text) = event.content
                    && !text.body.trim().is_empty()
                {
                    if event
                        .source
                        .participant_id
                        .as_ref()
                        .map(ParticipantId::as_str)
                        != Some(name)
                    {
                        return Err("Incorrect transcript attribution".into());
                    }
                    println!("{name} | {}", text.body);
                    return Ok(());
                }
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| format!("Missing transcript for {name}"))?
}
