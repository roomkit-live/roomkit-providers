//! Ordered media inputs on the Responses API, including native SAM mask records.
use super::{
    MetaMedia,
    media::{invalid, malformed, valid_id},
    video::media_url,
};
use futures_util::stream::BoxStream;
use roomkit_ai::ProviderError;
use roomkit_providers_client::items::items;
use serde::Deserialize;
use serde_json::{Value, json};

/// A single media part. File variants hold a Files API id.
/// Audio URLs must be inline data URIs. PDFs use File.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaInput {
    /// Public or inline image.
    ImageUrl(String),
    /// Public or inline clip.
    VideoUrl(String),
    /// Inline audio.
    AudioUrl(String),
    /// Uploaded document or media.
    File(String),
    /// Uploaded image.
    ImageFile(String),
    /// Uploaded video.
    VideoFile(String),
    /// Uploaded audio.
    AudioFile(String),
}
impl std::fmt::Debug for MediaInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MediaInput(..)")
    }
}

impl MediaInput {
    fn part(&self, sam: bool) -> Result<Value, ProviderError> {
        let part = match self {
            Self::ImageUrl(url) if media_url(url, "image") => {
                json!({"type":"input_image","image_url":url})
            }
            Self::VideoUrl(url) if media_url(url, "video") => {
                json!({"type":"input_video","video_url":url})
            }
            Self::VideoFile(id) if valid_id(id) => json!({"type":"input_video","file_id":id}),
            Self::ImageFile(id) if !sam && valid_id(id) => {
                json!({"type":"input_image","file_id":id})
            }
            Self::File(id) if !sam && valid_id(id) => json!({"type":"input_file","file_id":id}),
            Self::AudioFile(id) if !sam && valid_id(id) => {
                json!({"type":"input_audio","file_id":id})
            }
            Self::AudioUrl(url) if !sam && url.starts_with("data:") && media_url(url, "audio") => {
                json!({"type":"input_audio","audio_url":url})
            }
            Self::ImageUrl(_)
            | Self::VideoUrl(_)
            | Self::AudioUrl(_)
            | Self::File(_)
            | Self::ImageFile(_)
            | Self::VideoFile(_)
            | Self::AudioFile(_) => {
                return Err(invalid("invalid media input for the selected Meta model"));
            }
        };
        Ok(part)
    }
}
fn request(model: &str, prompt: &str, media: &[MediaInput]) -> Result<Vec<u8>, ProviderError> {
    let sam = model == "sam-3.1";
    if prompt.trim().is_empty()
        || media.is_empty()
        || (sam && media.len() != 1)
        || !(sam
            || ["muse-ember-", "muse-spark-", "muse-wonder-"]
                .iter()
                .any(|p| model.starts_with(p)))
        || model.ends_with("-contributor")
    {
        return Err(invalid(
            "expected a Muse media request or one SAM 3.1 image or video",
        ));
    }
    let mut parts = vec![json!({"type":"input_text","text":prompt})];
    for item in media {
        parts.push(item.part(sam)?);
    }
    Ok(json!({"model":model,"stream":true,"input":[{"type":"message","role":"user","content":parts}]}).to_string().into_bytes())
}

impl MetaMedia {
    /// Stream output text for a media question, or intact special-token text for SAM 3.1.
    /// SAM emits zero or more records and can split a mask across several deltas.
    /// # Errors
    /// A missing completion event, invalid input or a service failure ends the stream with an error.
    pub fn stream<'a>(
        &'a self,
        model: &str,
        prompt: &str,
        media: &[MediaInput],
    ) -> BoxStream<'a, Result<String, ProviderError>> {
        let body = request(model, prompt, media);
        Box::pin(items(move |out| async move {
            let result: Result<(), ProviderError> = async {
                let mut stream = self.responses(&body?).await?;
                while let Some(line) = stream.next().await.map_err(|e| self.failed(&e))? {
                    if line == "[DONE]" {
                        break;
                    }
                    let event: Value = serde_json::from_str(&line)
                        .map_err(|_| malformed("invalid Meta Responses event"))?;
                    match event.get("type").and_then(Value::as_str) {
                        Some("response.output_text.delta") => {
                            let delta = event
                                .get("delta")
                                .and_then(Value::as_str)
                                .ok_or_else(|| malformed("invalid Meta text delta"))?;
                            out.give(Ok(delta.to_owned())).await;
                        }
                        Some("response.completed") => return Ok(()),
                        Some("response.incomplete" | "response.failed" | "error") => {
                            return Err(malformed("Meta Responses generation failed"));
                        }
                        _ => {}
                    }
                }
                Err(malformed("Meta stream closed before response.completed"))
            }
            .await;
            if let Err(error) = result {
                out.give(Err(error)).await;
            }
        }))
    }
}
