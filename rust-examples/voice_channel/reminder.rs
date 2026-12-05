//! A reminder from the application while the assistant is speaking.
use roomkit::{
    ChannelError, DeliverOptions, RoomKit, WaitForIdle, WaitForIdleOptions,
    model::{ChannelId, DeliveryOutcomeStatus},
    voice::VoiceSession,
};
use roomkit_providers_local_audio::{AudioPlayedCallback, LocalAudioBackend};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

const MESSAGE: &str = "Remind the caller that their tea is ready, in the caller's language.";

pub(super) async fn while_listening(
    listening: impl Future<Output = Result<(), ChannelError>>,
    reminder: impl Future<Output = Result<(), ChannelError>>,
) -> Result<(), ChannelError> {
    tokio::pin!(listening);
    tokio::select! {
        ended = &mut listening => return ended,
        published = reminder => published?,
    }
    listening.await
}

pub(super) async fn on_first_reply(
    kit: &RoomKit,
    backend: &LocalAudioBackend,
    session: &VoiceSession,
    assistant: &ChannelId,
) -> Result<(), ChannelError> {
    println!("Ask for a short poem. The first spoken reply will trigger a reminder.");
    let started = Arc::new(Notify::new());
    let baseline = backend.rendered_samples(session);
    let unsubscribe = backend.on_audio_played(notify_when_playing(Arc::clone(&started), baseline));
    started.notified().await;
    unsubscribe();

    println!("First reply reached the speaker. Calling kit.deliver() with WaitForIdle.");
    deliver(kit, session, assistant).await
}

async fn deliver(
    kit: &RoomKit,
    session: &VoiceSession,
    assistant: &ChannelId,
) -> Result<(), ChannelError> {
    let outcome = kit
        .deliver(
            &session.room_id,
            MESSAGE,
            DeliverOptions {
                channel_id: Some(session.channel_id.clone()),
                addressed_to: Some(vec![assistant.clone()]),
                strategy: Some(Arc::new(WaitForIdle::new(WaitForIdleOptions {
                    buffer: Duration::from_secs(1),
                    playback_timeout: Duration::from_secs(120),
                }))),
                ..Default::default()
            },
        )
        .await?;
    if outcome.status != DeliveryOutcomeStatus::Sent {
        return Err(format!(
            "Reminder delivery {:?}: {:?} {:?}",
            outcome.status, outcome.reason, outcome.error
        )
        .into());
    }
    println!("Reminder published. Listening continues.");
    Ok(())
}

fn notify_when_playing(started: Arc<Notify>, baseline: u64) -> AudioPlayedCallback {
    Arc::new(move |_, frame| {
        if frame
            .metadata
            .get("rendered_samples")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|samples| samples > baseline)
        {
            started.notify_one();
        }
    })
}

#[cfg(test)]
#[path = "reminder_tests.rs"]
mod tests;
