//! Run the actual AGC2 without audio hardware.
use super::*;
use roomkit::voice::AudioFrameOptions;

fn pcm(data: Vec<u8>, rate: u32, channels: u16) -> Result<AudioFrame, ChannelError> {
    Ok(AudioFrame::new(
        data.into(),
        AudioFrameOptions {
            sample_rate: rate,
            channels,
            timestamp_ms: Some(70.0),
            ..Default::default()
        },
    )?)
}

#[test]
fn gain_is_independent_of_mic_block_boundaries_and_streams() -> Result<(), ChannelError> {
    let provider = WebRtcAgcProvider::default();
    let input: Vec<_> = (0..1600)
        .flat_map(|i| ((i % 80_i16 - 40) * 20).to_le_bytes())
        .collect();
    let frame = pcm(input, 16000, 1)?;
    let whole = provider.process(&frame, "whole")?;
    assert_eq!(whole.timestamp_ms, frame.timestamp_ms);
    assert!(
        whole.metadata["gain_applied_db"]
            .as_f64()
            .is_some_and(|gain| gain > 0.1)
    );
    let mut collected = Vec::new();
    for chunk in frame.data.chunks(320) {
        let part = provider.process(&pcm(chunk.to_vec(), 16000, 1)?, "pieces")?;
        assert_eq!(part.data.len(), chunk.len());
        collected.extend_from_slice(&part.data);
    }
    assert_eq!(collected, whole.data);
    assert!(
        whole
            .data
            .get(..320)
            .is_some_and(|start| start.iter().any(|s| *s != 0))
    );
    provider.reset("whole");
    assert_eq!(provider.process(&frame, "whole")?, whole);
    provider.close();
    assert_eq!(provider.process(&frame, "other")?, frame);
    Ok(())
}

#[test]
fn microphone_formats_keep_their_rate_length_and_channels() -> Result<(), ChannelError> {
    let provider = WebRtcAgcProvider::default();
    for rate in [8000u32, 16000, 32000, 44100, 48000] {
        for channels in [1u16, 2] {
            let samples = usize::try_from(rate / 100)? * usize::from(channels);
            let frame = pcm(500i16.to_le_bytes().repeat(samples * 2), rate, channels)?;
            let result = provider.process(&frame, "mic")?;
            assert_eq!(result.data.len(), frame.data.len());
            assert_eq!(result.channels, channels);
            assert_eq!(result.sample_rate, rate);
            assert!(result.data.iter().any(|b| *b != 0));
        }
    }
    Ok(())
}

#[test]
fn final_fragment_and_format_discontinuity_do_not_lose_or_reorder_audio() -> Result<(), ChannelError>
{
    let provider = WebRtcAgcProvider::default();
    let short = pcm(1234i16.to_le_bytes().repeat(47), 16_000, 1)?;
    assert_eq!(provider.process(&short, "caller")?.data, short.data);
    let packet = pcm(4321i16.to_le_bytes().repeat(199), 16_000, 1)?;
    let first = provider.process(&packet, "caller")?;
    assert_eq!(first.data.len(), packet.data.len());
    assert!(
        first
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .all(|s| i16::from_le_bytes([s[0], s[1]]) > 0)
    );
    let unsupported = pcm(vec![0; 320], 22_050, 1)?;
    assert!(provider.process(&unsupported, "caller").is_err());
    assert_eq!(
        provider.process(&packet, "caller")?,
        provider.process(&packet, "fresh")?
    );
    Ok(())
}

#[test]
fn small_device_callbacks_adapt_without_delaying_the_end_of_input() -> Result<(), ChannelError> {
    let provider = WebRtcAgcProvider::default();
    let short = pcm(500_i16.to_le_bytes().repeat(256), 48_000, 1)?;
    let mut latest = short.clone();
    for _ in 0..40 {
        latest = provider.process(&short, "device")?;
        assert_eq!(latest.data.len(), short.data.len());
    }
    assert!(
        latest.metadata["gain_applied_db"]
            .as_f64()
            .is_some_and(|db| db > 1.0)
    );
    let final_sample = pcm(900_i16.to_le_bytes().to_vec(), 48_000, 1)?;
    let tail = provider.process(&final_sample, "device")?;
    assert!(i16::from_le_bytes(tail.data.as_ref().try_into()?) > 900);
    let loud = pcm(
        [28000_i16, 32000]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect(),
        48_000,
        1,
    )?;
    let output = provider.process(&loud, "device")?;
    let levels: Vec<_> = output
        .data
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect();
    assert!(
        levels[1] > levels[0],
        "a loud fragment must preserve the relative peaks"
    );
    Ok(())
}

#[test]
fn resampled_rates_preserve_an_impulse_across_a_callback_boundary() -> Result<(), ChannelError> {
    for rate in [8_000, 44_100] {
        let provider = WebRtcAgcProvider::default();
        let count = usize::try_from(rate / 100)?;
        let mut head = vec![0_i16; count / 2];
        *head.last_mut().unwrap() = 4000;
        let head = pcm(
            head.into_iter().flat_map(i16::to_le_bytes).collect(),
            rate,
            1,
        )?;
        assert_eq!(provider.process(&head, "mic")?.data, head.data);
        let tail = pcm(vec![0; 2 * (count - count / 2)], rate, 1)?;
        assert_eq!(provider.process(&tail, "mic")?.data, tail.data);
    }
    Ok(())
}
