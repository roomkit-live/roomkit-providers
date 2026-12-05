//! Show where a turn reached when listening to the reminder demonstration.
use roomkit::{
    ChannelError, HookExecution, HookOptions, HookTrigger, RoomKit,
    model::{HookResult, RoomContext, RoomEvent, hook::AllowOptions},
    voice::{BargeInEvent, SpeechBoundary, TranscriptionEvent, VoiceBackend},
};
use roomkit_ai::AiResponseEvent;
use roomkit_providers_local_audio::LocalAudioBackend;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn observe(kit: &RoomKit, backend: &LocalAudioBackend) -> Result<(), ChannelError> {
    observe_device(backend);
    kit.hook(
        HookTrigger::OnTranscription,
        |event: TranscriptionEvent, _: RoomContext| {
            println!("You: {}", event.text);
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions::default(),
    )?;
    let observer = HookOptions {
        execution: HookExecution::Async,
        ..Default::default()
    };
    observe_room(kit, observer)
}

fn observe_room(kit: &RoomKit, observer: HookOptions) -> Result<(), ChannelError> {
    kit.hook(
        HookTrigger::OnError,
        |event: RoomEvent, _: RoomContext| {
            let kind = event
                .metadata
                .get("error_type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("error");
            println!("Room error on {}: {kind}", event.source.channel_id);
            async {}
        },
        observer.clone(),
    )?;
    kit.hook(
        HookTrigger::OnSpeechStart,
        |_: SpeechBoundary<true>, _: RoomContext| {
            println!("Deepgram detected speech.");
            async {}
        },
        observer.clone(),
    )?;
    kit.hook(
        HookTrigger::OnAiResponse,
        |answer: AiResponseEvent, _: RoomContext| {
            if answer.response_content.trim().is_empty() {
                println!(
                    "Assistant returned no text ({}).",
                    answer
                        .loop_end_reason
                        .as_deref()
                        .unwrap_or("unknown reason")
                );
            } else {
                println!("Assistant: {}", answer.response_content);
            }
            async {}
        },
        observer.clone(),
    )?;
    kit.hook(
        HookTrigger::OnBargeIn,
        |event: BargeInEvent, _: RoomContext| {
            println!("Interrupted after {} ms.", event.audio_position_ms);
            async {}
        },
        observer,
    )?;
    Ok(())
}

fn observe_device(backend: &LocalAudioBackend) {
    let detected = AtomicBool::new(false);
    let _remove = backend.on_audio_received(Arc::new(move |_, pcm| {
        if !detected.load(Ordering::Relaxed)
            && pcm
                .as_chunks::<2>()
                .0
                .iter()
                .any(|&b| i16::from_le_bytes(b).unsigned_abs() >= 328)
            && !detected.swap(true, Ordering::Relaxed)
        {
            println!("Microphone signal detected.");
        }
        Box::pin(std::future::ready(Ok(())))
    }));
    // The device counts rendered mono samples across the whole session, including interrupted replies.
    let _remove = backend.on_audio_played(Arc::new(move |_, frame| {
        if frame
            .metadata
            .get("playback_ended")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && let Some(total) = frame
                .metadata
                .get("rendered_samples")
                .and_then(serde_json::Value::as_u64)
        {
            let ms = total * 1000 / u64::from(frame.sample_rate);
            println!("Speaker drained ({ms} ms of audio rendered this session).");
        }
    }));
}
