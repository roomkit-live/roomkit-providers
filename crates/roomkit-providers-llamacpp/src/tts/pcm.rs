use futures_util::{StreamExt, stream};
use reqwest::{Response, header::CONTENT_TYPE};
use roomkit::{ChannelError, voice::AudioChunk};
use roomkit_providers_speech::Audio;

fn sample_rate(content_type: &str) -> Result<u32, ChannelError> {
    let mut fields = content_type.split(';').map(str::trim);
    if !fields
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("audio/pcm"))
    {
        return Err("llama.cpp returned a non-PCM speech response".into());
    }
    let mut rate = None;
    for field in fields {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim().to_ascii_lowercase().as_str() {
            "rate" => rate = Some(value.parse::<u32>()?),
            "channels" if value != "1" => return Err("expected mono speech".into()),
            "encoding" if !value.eq_ignore_ascii_case("signed-int") => {
                return Err("expected signed PCM".into());
            }
            "bits" if value != "16" => return Err("expected PCM16 speech".into()),
            _ => {}
        }
    }
    rate.filter(|r| *r > 0)
        .ok_or_else(|| "missing or invalid PCM sample rate".into())
}

pub(super) fn audio(response: Response) -> Result<Audio<'static>, ChannelError> {
    let header = response
        .headers()
        .get(CONTENT_TYPE)
        .ok_or("missing speech content type")?
        .to_str()?;
    let rate = sample_rate(header)?;
    Ok(stream::try_unfold(
        (response, None, false),
        move |(mut response, mut carry, sent)| async move {
            while let Some(bytes) = response
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)?
            {
                let mut data = Vec::with_capacity(bytes.len() + usize::from(carry.is_some()));
                data.extend(carry.take());
                data.extend_from_slice(&bytes);
                if !data.len().is_multiple_of(2) {
                    carry = data.pop();
                }
                if !data.is_empty() {
                    let chunk = AudioChunk {
                        sample_rate: rate,
                        ..AudioChunk::new(data.into())
                    };
                    return Ok(Some((chunk, (response, carry, true))));
                }
            }
            if carry.is_some() {
                return Err("truncated PCM sample from llama.cpp".into());
            }
            if !sent {
                return Err("llama.cpp returned an empty speech response".into());
            }
            Ok(None)
        },
    )
    .boxed())
}
