//! Inline small paths and stream larger recordings to a same-origin Files upload.
use super::{
    GeminiSTTProvider, Result, failed, invalid,
    recording::{inline, response},
    transport,
};
use crate::endpoint::KEY_HEADER;
use futures_util::stream;
use reqwest::{Body, RequestBuilder, Url};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::{fs::File, io::AsyncReadExt};

pub(super) struct Upload(Option<RequestBuilder>);
impl Upload {
    pub(super) async fn delete(&mut self) {
        if let Some(request) = self.0.as_ref().and_then(RequestBuilder::try_clone) {
            let _response = request.send().await;
            self.0 = None;
        }
    }
}
impl Drop for Upload {
    fn drop(&mut self) {
        // A cancelled transcription should still release its temporary file.
        if let (Some(request), Ok(handle)) = (self.0.take(), tokio::runtime::Handle::try_current())
        {
            handle.spawn(async move {
                let _response = request.send().await;
            });
        }
    }
}

fn mime(path: &Path) -> Result<&'static str> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "wav" | "wave" => Ok("audio/wav"),
        "mp3" => Ok("audio/mpeg"),
        "flac" => Ok("audio/flac"),
        "aac" => Ok("audio/aac"),
        "m4a" => Ok("audio/m4a"),
        "aiff" | "aif" => Ok("audio/aiff"),
        "opus" => Ok("audio/opus"),
        "oga" | "ogg" => Ok("audio/ogg"),
        _ => Err(invalid("unsupported audio file extension")),
    }
}

async fn start(provider: &GeminiSTTProvider, kind: &str, size: u64) -> Result<Url> {
    let path = provider.base.join("/upload/v1beta/files")?;
    let result = provider
        .http
        .post(path)
        .header(KEY_HEADER, &provider.cfg.api_key)
        .header("x-goog-upload-protocol", "resumable")
        .header("x-goog-upload-command", "start")
        .header("x-goog-upload-header-content-length", size)
        .header("x-goog-upload-header-content-type", kind)
        .header("content-type", "application/json")
        .body(json!({"file":{"mimeType":kind}}).to_string())
        .send()
        .await
        .map_err(transport)?;
    if !result.status().is_success() {
        return Err(failed(
            "Gemini refused the upload",
            Some(result.status().as_u16()),
        ));
    }
    result
        .headers()
        .get("x-goog-upload-url")
        .and_then(|s| s.to_str().ok())
        .and_then(|s| Url::parse(s).ok())
        .filter(|url| {
            url.origin() == provider.base.origin()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(|| failed("invalid Gemini upload endpoint", None))
}

async fn upload(provider: &GeminiSTTProvider, kind: &str, file: File, size: u64) -> Result<Value> {
    let url = start(provider, kind, size).await?;
    let chunks = stream::try_unfold(file.take(size), |mut file| async move {
        let mut bytes = vec![0; 256 * 1024];
        let n = file.read(&mut bytes).await?;
        bytes.truncate(n);
        Ok::<_, std::io::Error>((n > 0).then_some((bytes, file)))
    });
    let result = provider
        .http
        .post(url)
        .header("x-goog-upload-command", "upload, finalize")
        .header("x-goog-upload-offset", "0")
        .header("content-type", kind)
        .header("content-length", size)
        .body(Body::wrap_stream(chunks))
        .send()
        .await
        .map_err(transport)?;
    response(result).await
}

pub(super) async fn prepare(
    provider: &GeminiSTTProvider,
    path: &Path,
) -> Result<(Value, Option<Upload>)> {
    let kind = mime(path)?;
    if !tokio::fs::metadata(path).await?.is_file() {
        return Err(invalid("expected an audio file"));
    }
    let file = File::open(path).await?;
    let size = file.metadata().await?.len();
    if size <= u64::try_from(provider.cfg.max_inline_bytes)? {
        let mut bytes = Vec::new();
        file.take(size).read_to_end(&mut bytes).await?;
        return Ok((inline(kind, &bytes)?, None));
    }
    let value = upload(provider, kind, file, size).await?;
    let name = value
        .pointer("/file/name")
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix("files/"))
        .filter(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or_else(|| failed("invalid Gemini file name", None))?;
    let url = provider.base.join(&format!("/v1beta/files/{name}"))?;
    let cleanup = Upload(Some(
        provider
            .http
            .delete(url)
            .header(KEY_HEADER, &provider.cfg.api_key)
            .timeout(Duration::from_secs(10)),
    ));
    let uri = value
        .pointer("/file/uri")
        .and_then(Value::as_str)
        .ok_or_else(|| failed("missing Gemini file URI", None))?;
    Ok((
        json!({"type":"audio","uri":uri,"mime_type":kind}),
        Some(cleanup),
    ))
}
