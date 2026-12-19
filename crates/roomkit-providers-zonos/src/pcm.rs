use super::SAMPLE_RATE;
use futures_util::{StreamExt, stream};
use reqwest::{Response, header::CONTENT_TYPE};
use roomkit::{ChannelError, voice::AudioChunk};
use roomkit_providers_speech::Audio;

pub(super) fn audio(response: Response) -> Result<Audio<'static>, ChannelError> {
    let mime = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next());
    if !mime.is_some_and(|v| v.trim().eq_ignore_ascii_case("audio/pcm")) {
        return Err("expected ZONOS3 audio/pcm".into());
    }
    for (header, expected) in [
        ("x-audio-format", "float32"),
        ("x-audio-channels", "1"),
        ("x-audio-sample-rate", "44100"),
    ] {
        if response.headers().get(header).is_none_or(|v| v != expected) {
            return Err(format!("unexpected ZONOS3 {header}").into());
        }
    }
    // Own the response inside this stream so cancelling playback closes the HTTP body.
    Ok(stream::try_unfold(
        (response, Vec::new(), false),
        |(mut response, mut tail, sent)| async move {
            while let Some(bytes) = response
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)?
            {
                let pcm = decode(&mut tail, &bytes)?;
                if !pcm.is_empty() {
                    let chunk = AudioChunk {
                        sample_rate: SAMPLE_RATE,
                        ..AudioChunk::new(pcm.into())
                    };
                    return Ok(Some((chunk, (response, tail, true))));
                }
            }
            if !sent || !tail.is_empty() {
                return Err("empty or truncated ZONOS3 audio".into());
            }
            Ok(None)
        },
    )
    .boxed())
}

fn decode(pending: &mut Vec<u8>, bytes: &[u8]) -> Result<Vec<u8>, ChannelError> {
    pending.extend_from_slice(bytes);
    let mut pcm = Vec::with_capacity(pending.len() / 4 * 2);
    for &sample in pending.as_chunks::<4>().0 {
        let x = f32::from_le_bytes(sample);
        if !x.is_finite() {
            return Err("non-finite ZONOS3 sample".into());
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "clipped and rounded to ZONOS3 WAV levels"
        )]
        let y = (x.clamp(-1., 1.) * 32767.).round_ties_even() as i16;
        pcm.extend_from_slice(&y.to_le_bytes());
    }
    pending.drain(..pcm.len() * 2);
    Ok(pcm)
}
#[test]
fn converts_split_samples_and_clips() {
    let wire = [-2f32, -0.5, 0., 0.5, 1.5].map(f32::to_le_bytes).concat();
    for size in 1..=wire.len() {
        let mut pending = vec![];
        let pcm: Vec<_> = wire
            .chunks(size)
            .flat_map(|b| decode(&mut pending, b).unwrap())
            .collect();
        assert_eq!(
            pcm,
            [-32767i16, -16384, 0, 16384, 32767]
                .map(i16::to_le_bytes)
                .concat()
        );
        assert_eq!(pending, Vec::<u8>::new());
    }
    assert!(decode(&mut vec![], &f32::NAN.to_le_bytes()).is_err());
}
