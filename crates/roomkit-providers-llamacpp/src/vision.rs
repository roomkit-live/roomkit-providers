//! One processed camera frame per multimodal chat request.
use crate::LlamaCpp;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use roomkit::{
    ChannelError,
    model::Metadata,
    video::{VideoFrame, VideoFuture, VisionProvider, VisionResult},
};
use roomkit_ai::{
    AiContentPart, AiContext, AiImagePart, AiMessage, AiProvider, AiRole, AiTextPart,
    image::to_data_uri,
};
use serde_json::json;

const DEFAULT_PROMPT: &str = "Describe what you see in this image briefly and precisely. \
    Include key objects, people, actions, and any visible text.";

impl VisionProvider for LlamaCpp {
    fn name(&self) -> &'static str {
        self.label()
    }

    fn supports_response_schema(&self) -> bool {
        AiProvider::supports_response_schema(self)
    }

    fn warmup(&self) -> VideoFuture<'_> {
        Box::pin(async move { Ok(self.start().await?) })
    }

    fn close(&self) -> VideoFuture<'_> {
        Box::pin(async move {
            AiProvider::close(self).await;
            Ok(())
        })
    }

    fn analyze_frame<'a>(
        &'a self,
        frame: &'a VideoFrame,
        prompt: Option<&'a str>,
        response_schema: Option<&'a Metadata>,
    ) -> VideoFuture<'a, VisionResult> {
        Box::pin(async move {
            let frame = frame.clone();
            let image = tokio::task::spawn_blocking(move || encode(&frame)).await??;
            let query = prompt.filter(|s| !s.is_empty()).unwrap_or(DEFAULT_PROMPT);
            let message = AiMessage::new(
                AiRole::User,
                vec![
                    AiContentPart::Text(AiTextPart::new(query)),
                    AiContentPart::Image(image),
                ],
            );
            let answer = self
                .generate(&AiContext {
                    messages: vec![message],
                    temperature: 0.3,
                    response_schema: response_schema.cloned(),
                    ..Default::default()
                })
                .await?;
            // Chat may return tool calls instead of schema-validated content.
            // This single-frame request never offers a tool to the model.
            if !answer.tool_calls.is_empty() {
                return Err("unexpected tool call in a vision response".into());
            }
            let mut result = VisionResult::new(answer.content.trim().to_owned());
            result
                .metadata
                .insert("model".into(), json!(self.model_name()));
            result.metadata.insert(
                "usage".into(),
                json!({
                    "prompt_tokens": prompt_tokens(&answer.usage),
                    "completion_tokens": answer.usage.get("output_tokens")
                }),
            );
            Ok(result)
        })
    }
}

// RoomKit chat counts cached tokens separately. Vision reports the whole prompt.
fn prompt_tokens(usage: &Metadata) -> Option<u64> {
    let count = |key: &str| usage.get(key).and_then(serde_json::Value::as_u64);
    count("input_tokens")?
        .checked_add(count("cache_read_input_tokens").unwrap_or_default())?
        .checked_add(count("cache_creation_input_tokens").unwrap_or_default())
}

fn encode(frame: &VideoFrame) -> Result<AiImagePart, ChannelError> {
    let (width, height) = (frame.width, frame.height);
    // The JPEG encoder asserts that the supplied buffer matches the dimensions.
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3));
    if width == 0 || height == 0 || expected != Some(frame.data.len()) {
        return Err("invalid packed RGB frame dimensions".into());
    }
    let mut rgb;
    let pixels = match frame.codec.as_str() {
        "raw_rgb24" => &frame.data[..],
        "raw_bgr24" => {
            rgb = frame.data.to_vec();
            for pixel in rgb.as_chunks_mut::<3>().0 {
                pixel.swap(0, 2);
            }
            &rgb
        }
        _ => return Err("llama.cpp vision requires raw_rgb24 or raw_bgr24".into()),
    };
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 85).encode(
        pixels,
        width,
        height,
        ExtendedColorType::Rgb8,
    )?;
    Ok(AiImagePart::new(to_data_uri(&jpeg, "image/jpeg")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::video::VideoFrameOptions;

    #[test]
    fn reject_malformed_and_undecoded_frames() -> Result<(), ChannelError> {
        let mut frame = VideoFrame::new(
            vec![0; 3].into(),
            VideoFrameOptions {
                codec: "raw_rgb24".into(),
                width: 2,
                height: 1,
                ..Default::default()
            },
        )?;
        assert!(encode(&frame).is_err());
        frame.width = u32::MAX;
        frame.height = u32::MAX;
        assert!(encode(&frame).is_err());
        frame.width = 1;
        frame.height = 1;
        for codec in ["raw_nv12", "h264"] {
            frame.codec = codec.into();
            assert!(encode(&frame).is_err());
        }
        Ok(())
    }
}
