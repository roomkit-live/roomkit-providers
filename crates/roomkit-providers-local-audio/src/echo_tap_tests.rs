//! Native transport capture through the public channel (RFC §12.3.15-014/015).
use super::tests::{attach, mock_devices, named_session, received};
use super::*;
use bytes::Bytes;
use roomkit::{
    AttachChannelOptions, Channel, RoomKit, RoomKitOptions, VoiceChannel, VoiceChannelOptions,
    framework_aware,
    voice::{
        AecProvider, AudioFrame,
        pipeline::{AudioPipelineConfig, PipelineDebugTaps},
    },
};
use std::{fs, path::Path};
use tokio::sync::mpsc;

#[derive(Debug, Default)]
struct Canceller(Mutex<Vec<u8>>);
impl AecProvider for Canceller {
    fn name(&self) -> &'static str {
        "test"
    }
    fn feed_reference(&self, frame: &AudioFrame, _: &str) {
        lock(&self.0).extend_from_slice(&frame.data);
    }
    fn process(&self, mut frame: AudioFrame, _: &str) -> AudioFrame {
        frame.data = Bytes::from(vec![0; frame.data.len()]);
        frame
    }
}

#[tokio::test]
async fn microphone_and_reference_wavs_follow_delivered_device_frames() -> Result<(), ChannelError>
{
    let dir = std::env::temp_dir().join(format!("roomkit-native-aec-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let result = record_native_inputs(&dir).await;
    fs::remove_dir_all(dir)?;
    result
}

async fn record_native_inputs(dir: &Path) -> Result<(), ChannelError> {
    let canceller = Arc::new(Canceller::default());
    let mut backend = LocalAudioBackend::new(LocalAudioOptions {
        aec: Some(Arc::<Canceller>::clone(&canceller)),
        input_sample_rate: 16000,
        output_sample_rate: 32000,
        rt_prebuffer_ms: 0,
        mute_mic_during_playback: false,
        ..Default::default()
    })?;
    backend.open = mock_devices;
    let backend = Arc::new(backend);
    let session = named_session("listener");
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = VoiceChannel::new(
        session.channel_id.clone(),
        VoiceChannelOptions {
            backend: Some(Arc::<LocalAudioBackend>::clone(&backend)),
            pipeline: Some(AudioPipelineConfig {
                debug_taps: Some(PipelineDebugTaps {
                    output_dir: dir.to_str().unwrap().into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let room = kit
        .create_room(roomkit::CreateRoomOptions {
            room_id: Some(session.room_id.clone()),
            ..Default::default()
        })
        .await?
        .id;
    let binding = kit
        .attach_channel(&room, &session.channel_id, AttachChannelOptions::default())
        .await?;
    let input = voice.bind_session(Arc::clone(&session), &room, binding.clone())?;
    let media = attach(&backend, &session).await;
    // Registered after the channel: receipt means its input was queued.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _remove = backend.on_audio_received(Arc::new(move |_, pcm| {
        tx.send(pcm).unwrap();
        Box::pin(async { Ok(()) })
    }));
    for (access, muted) in [
        (roomkit::model::Access::ReadOnly, false),
        (roomkit::model::Access::ReadWrite, true),
    ] {
        let mut blocked = binding.clone();
        blocked.access = access;
        blocked.muted = muted;
        voice.update_binding(&room, &blocked)?;
        media.capture(media::pcm_bytes(&[88; 20]), None);
        received(&mut rx).await;
        assert!(fs::read_dir(dir)?.next().is_none());
    }
    voice.update_binding(&room, &binding)?;
    let original = media::pcm_bytes(&[29; 160]);
    media.capture(original.clone(), None); // No playback yet.
    assert_eq!(received(&mut rx).await.len(), original.len());
    let tone = media::pcm_bytes(&[1200; 320]);
    media.append(&session, &tone)?;
    media.render(&mut [0; 320], None);
    for samples in [51, 110] {
        media.capture(media::pcm_bytes(&vec![33; samples]), None);
        received(&mut rx).await;
    }
    input.finish_input();
    input.wait().await?;
    // The device can still be open after the channel has ended its finite input.
    media.capture(media::pcm_bytes(&[99; 16]), None);
    received(&mut rx).await;
    voice.unbind_session(&session);
    backend.disconnect(&session).await?;
    let cut = named_session("cut");
    let _input = voice.bind_session(Arc::clone(&cut), &room, binding)?;
    let media = attach(&backend, &cut).await;
    media.capture(media::pcm_bytes(&[77; 16]), None);
    received(&mut rx).await;
    voice.unbind_session(&cut);
    kit.close().await?;
    let sizes = ["00_transport_raw", "08_aec_reference", "01_raw"].map(|stage| {
        fs::metadata(dir.join(format!("cut_{stage}.wav")))
            .ok()
            .map(|m| m.len())
    });
    assert!(sizes.iter().all(|size| *size == sizes[0]));
    check_recordings(dir, &original, &lock(&canceller.0))
}

fn check_recordings(dir: &Path, original: &Bytes, reference: &[u8]) -> Result<(), ChannelError> {
    assert!(!reference.is_empty() && reference.iter().any(|&b| b != 0));
    assert!(reference.len() <= 322);
    let mut expected_reference = vec![0; original.len()];
    expected_reference.extend(reference);
    expected_reference.resize(642, 0);
    let expected_raw = [original.as_ref(), &media::pcm_bytes(&[33; 161])].concat();
    let wav = |stage| fs::read(dir.join(format!("listener_{stage}.wav")));
    let raw = wav("00_transport_raw")?;
    let reference = wav("08_aec_reference")?;
    let processed = wav("01_raw")?;
    assert_eq!(raw[..44], reference[..44]);
    assert_eq!(raw[..44], processed[..44]);
    assert_eq!(raw[44..], expected_raw);
    assert_eq!(reference[44..], expected_reference);
    assert_eq!(processed[44..], [0; 642]);
    assert_eq!(processed, wav("02_post_aec")?);
    Ok(())
}
