use super::{Cipher, camera, config, read_audio, red, red_times, voice};
use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    recorder::{MediaRecorder, RecordingTrack},
};
use roomkit_providers_ffmpeg::FfmpegMediaRecorder;
use std::{fs, sync::Arc};

#[test]
fn two_publishers_keep_distinct_streams_when_one_leaves() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let handle = recorder.on_recording_start(&config(&dir))?;
    let mic = voice();
    let mono = RecordingTrack {
        participant_id: Some("two".into()),
        ..RecordingTrack::new("other".into(), "audio".into(), "other".into())
    };
    let screen = camera("screen_share", "raw_rgb24");
    for track in [&mic, &mono, &screen] {
        recorder.on_track_added(&handle, track)?;
    }
    recorder.on_data(&handle, &mic, &[0; 640], None)?;
    recorder.on_track_removed(&handle, &mic)?;
    recorder.on_data(&handle, &mono, &[0; 320], None)?;
    recorder.on_data(&handle, &screen, &red("raw_rgb24"), None)?;
    let result = recorder.on_recording_stop(&handle)?;
    assert_eq!(result.tracks, [mic, mono, screen]);
    let file = av::format::input(&result.url)?;
    assert_eq!(file.nb_streams(), 3);
    for (index, channels) in [(0, 2), (1, 1)] {
        let stream = file.stream(index).unwrap();
        let audio = av::codec::Context::from_parameters(stream.parameters())?
            .decoder()
            .audio()?;
        assert_eq!(audio.channels(), channels);
        assert_eq!(audio.rate(), 16000);
    }
    assert_eq!(red_times(&result.url)?, [0]);
    Ok(())
}

#[test]
fn failed_open_does_not_claim_someone_elses_file() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let mut cfg = config(&dir);
    cfg.encryption = Some(Arc::new(Cipher(false)));
    let handle = recorder.on_recording_start(&cfg)?;
    fs::write(&handle.path, b"unrelated")?;
    recorder.on_track_added(&handle, &voice())?;
    assert!(
        recorder
            .on_data(&handle, &voice(), &[0; 640], None)
            .is_err()
    );
    assert!(recorder.on_recording_stop(&handle).is_err());
    assert_eq!(fs::read(&handle.path)?, b"unrelated");
    Ok(())
}

#[test]
fn encrypted_recording_rejects_playlist_output_and_unsafe_paths() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let mut cfg = config(&dir);
    cfg.format = "m3u8".into();
    assert!(recorder.on_recording_start(&cfg).is_err());
    cfg.encryption = Some(Arc::new(Cipher(false)));
    for format in ["m3u8", "mp4/../../side", ""] {
        cfg.format = format.into();
        assert!(recorder.on_recording_start(&cfg).is_err());
    }
    cfg.format = "mp4".into();
    for storage in ["a/../b", "s3://bucket"] {
        cfg.storage = storage.into();
        assert!(recorder.on_recording_start(&cfg).is_err());
    }
    let empty = recorder.on_recording_start(&config(&dir))?;
    let result = recorder.on_recording_stop(&empty)?;
    assert_eq!(result.size_bytes, 0);
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn raw_tap_learns_dimensions_and_discards_preroll() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let handle = recorder.on_recording_start(&config(&dir))?;
    let mic = voice();
    let image = camera("video", "raw_bgr24");
    let declaration = RecordingTrack {
        codec: String::new(),
        width: None,
        height: None,
        ..image.clone()
    };
    recorder.on_track_added(&handle, &mic)?;
    recorder.on_track_added(&handle, &declaration)?;
    recorder.on_data(&handle, &mic, &vec![0; 64000], Some(1.))?;
    recorder.on_data(&handle, &image, &red(&image.codec), Some(1001.))?;
    recorder.on_data(&handle, &mic, &vec![0; 12800], Some(1001.))?;
    let result = recorder.on_recording_stop(&handle)?;
    assert_eq!(result.tracks, [mic, image]);
    assert_eq!(red_times(&result.url)?, [0]);
    assert!((3200..=4096).contains(&read_audio(&result.url)?.len()));
    Ok(())
}

#[test]
fn audio_before_encoded_camera_preserves_both_tracks() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/python_video.json"))?;
    for codec in ["h264", "vp8", "vp9", "av1"] {
        let handle = recorder.on_recording_start(&config(&dir))?;
        let mic = voice();
        let image = RecordingTrack {
            codec: codec.into(),
            width: None,
            height: None,
            ..camera("video", codec)
        };
        recorder.on_track_added(&handle, &mic)?;
        recorder.on_track_added(&handle, &image)?;
        recorder.on_data(&handle, &mic, &[0; 640], Some(0.))?;
        let value = &fixture[codec];
        let hex = if codec == "h264" { &value[0] } else { value }
            .as_str()
            .unwrap();
        let data = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        recorder.on_data(&handle, &image, &data, Some(20.))?;
        recorder.on_data(&handle, &mic, &vec![0; 12800], Some(20.))?;
        let result = recorder.on_recording_stop(&handle)?;
        assert_eq!(result.tracks.len(), 2, "{codec}");
        let picture = &result.tracks[1];
        assert_eq!((picture.width, picture.height), (Some(128), Some(96)));
        let mut file = av::format::input(&result.url)?;
        assert_eq!(file.nb_streams(), 2);
        assert_eq!(file.packets().filter(|(s, _)| s.index() == 1).count(), 1);
    }
    Ok(())
}

#[test]
fn all_pcm_formats_reach_lossless_stereo_with_their_original_levels() -> Result<(), ChannelError> {
    let dir = tempfile::tempdir()?;
    let recorder = FfmpegMediaRecorder::new();
    let mut cfg = config(&dir);
    cfg.audio_codec = "pcm_s16le".into();
    cfg.format = "wav".into();
    for (codec, sample) in [
        ("pcm_s8", vec![64, 192]),
        ("pcm_u8", vec![192, 64]),
        ("pcm_s16le", vec![0, 64, 0, 192]),
        ("pcm_s32le", vec![0, 0, 0, 64, 0, 0, 0, 192]),
        (
            "pcm_f32le",
            [0.5f32, -0.5]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ),
    ] {
        let handle = recorder.on_recording_start(&cfg)?;
        let mic = RecordingTrack {
            codec: codec.into(),
            sample_rate: Some(24000),
            ..voice()
        };
        recorder.on_track_added(&handle, &mic)?;
        for count in [160, 1024, 37] {
            recorder.on_data(&handle, &mic, &sample.repeat(count), None)?;
        }
        let result = recorder.on_recording_stop(&handle)?;
        let mut file = av::format::input(&result.url)?;
        let stream = file.stream(0).unwrap();
        let decoder = av::codec::Context::from_parameters(stream.parameters())?
            .decoder()
            .audio()?;
        assert_eq!((decoder.rate(), decoder.channels()), (24000, 2));
        let pcm = file
            .packets()
            .flat_map(|(_, p)| p.data().unwrap().to_vec())
            .collect::<Vec<_>>();
        assert_eq!(pcm, [0, 64, 0, 192].repeat(1221), "{codec}");
    }
    Ok(())
}
