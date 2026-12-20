//! Resumable Muse Video 2 jobs. Only create can start a paid generation.
use super::{
    MetaMedia,
    media::{invalid, malformed, valid_id},
};
use roomkit_ai::ProviderError;
use roomkit_providers_client::video::{VideoGenerationProvider, VideoJob, VideoStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// One source for a video input. Its kind must match the reference list.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoReference {
    /// Files API upload.
    FileId(String),
    /// Existing generation.
    VideoId(String),
    /// Image URL.
    ImageUrl(String),
    /// Video URL.
    VideoUrl(String),
    /// Audio URL.
    AudioUrl(String),
}

impl std::fmt::Debug for VideoReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VideoReference(..)")
    }
}

impl VideoReference {
    fn valid(&self, kind: &str) -> bool {
        match self {
            Self::FileId(id) => valid_id(id),
            Self::VideoId(id) => kind == "video" && valid_id(id),
            Self::ImageUrl(url) => kind == "image" && media_url(url, "image"),
            Self::AudioUrl(url) => kind == "audio" && media_url(url, "audio"),
            Self::VideoUrl(url) => kind == "video" && media_url(url, "video"),
        }
    }
}
pub(crate) fn media_url(url: &str, kind: &str) -> bool {
    if url.starts_with(&format!("data:{kind}/")) {
        return url
            .split_once(";base64,")
            .is_some_and(|(_, data)| !data.is_empty());
    }
    url::Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "https" | "http")
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// Prompt and optional references in @Image1, @Video1 and @Audio1 order.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetaVideoRequest {
    /// What to generate.
    pub prompt: String,
    /// Whole seconds, 4 through 30.
    pub duration: u8,
    /// One of 16:9, 9:16, 4:3, 3:4, 1:1 or 21:9.
    pub ratio: String,
    /// Up to twenty images.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reference_images: Vec<VideoReference>,
    /// Up to five clips.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reference_videos: Vec<VideoReference>,
    /// Up to five audio references.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reference_audios: Vec<VideoReference>,
    /// Continue from the last frame of this clip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_video: Option<VideoReference>,
    /// Pseudonymous user id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safety_identifier: Option<String>,
}

impl Default for MetaVideoRequest {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            duration: 10,
            ratio: "16:9".into(),
            reference_images: vec![],
            reference_videos: vec![],
            reference_audios: vec![],
            previous_video: None,
            safety_identifier: None,
        }
    }
}
impl std::fmt::Debug for MetaVideoRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaVideoRequest")
            .field("duration", &self.duration)
            .field("ratio", &self.ratio)
            .finish_non_exhaustive()
    }
}

impl MetaVideoRequest {
    fn body(&self) -> Result<Vec<u8>, ProviderError> {
        #[derive(Serialize)]
        struct Submission<'a> {
            model: &'static str,
            resolution: &'static str,
            #[serde(flatten)]
            request: &'a MetaVideoRequest,
        }
        if self.prompt.trim().is_empty()
            || !(4..=30).contains(&self.duration)
            || !matches!(
                self.ratio.as_str(),
                "16:9" | "9:16" | "4:3" | "3:4" | "1:1" | "21:9"
            )
        {
            return Err(invalid(
                "invalid Muse Video prompt, duration or aspect ratio",
            ));
        }
        for (kind, refs, limit) in [
            ("image", &self.reference_images, 20),
            ("video", &self.reference_videos, 5),
            ("audio", &self.reference_audios, 5),
        ] {
            if refs.len() > limit || !refs.iter().all(|r| r.valid(kind)) {
                return Err(invalid("invalid Muse Video references"));
            }
        }
        if self
            .previous_video
            .as_ref()
            .is_some_and(|v| !v.valid("video"))
            || self
                .safety_identifier
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.chars().count() > 64)
        {
            return Err(invalid("invalid previous_video or safety_identifier"));
        }
        serde_json::to_vec(&Submission {
            model: "muse-video-2.0",
            resolution: "720p",
            request: self,
        })
        .map_err(|_| invalid("invalid Muse Video request"))
    }
}

/// A resumable job. Persist the id before polling.
#[derive(Clone, Serialize, Deserialize)]
pub struct MetaVideoJob {
    /// Stable remote id.
    pub id: String,
    /// Lifecycle state.
    pub status: VideoStatus,
    /// Percentage when reported.
    pub progress: Option<u8>,
    /// Width x height.
    pub size: Option<String>,
    /// Clip duration as returned by Meta.
    pub seconds: Option<String>,
    /// Failure detail, including code, retryable and any block reasons.
    pub error: Option<Value>,
}

impl std::fmt::Debug for MetaVideoJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaVideoJob")
            .field("id", &self.id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}
impl MetaVideoJob {
    fn parse(data: &[u8], expected: Option<&str>) -> Result<Self, ProviderError> {
        let job: Self =
            serde_json::from_slice(data).map_err(|_| malformed("invalid Meta video job"))?;
        if !valid_id(&job.id)
            || expected.is_some_and(|id| id != job.id)
            || job.progress.is_some_and(|p| p > 100)
        {
            return Err(malformed("invalid Meta video job id or progress"));
        }
        Ok(job)
    }
}

impl MetaMedia {
    /// Submit a job exactly once. Persist the returned id before waiting.
    /// # Errors
    /// Returns a request or service error. A lost reply does not imply a lost job.
    pub async fn create(&self, request: &MetaVideoRequest) -> Result<MetaVideoJob, ProviderError> {
        let body = request.body()?;
        MetaVideoJob::parse(&self.video("/videos", Some(&body), false).await?, None)
    }

    /// Resume from an id, including in a new process.
    /// # Errors
    /// Returns an error for an invalid id or a failed lookup.
    pub async fn get(&self, id: &str) -> Result<MetaVideoJob, ProviderError> {
        if !valid_id(id) {
            return Err(invalid("invalid video id"));
        }
        MetaVideoJob::parse(
            &self.video(&format!("/videos/{id}"), None, false).await?,
            Some(id),
        )
    }

    /// Poll an existing job. Dropping this future stops polling only.
    /// # Errors
    /// A timeout or a failed lookup leaves the job resumable.
    pub async fn wait(
        &self,
        id: &str,
        interval: Duration,
        timeout: Duration,
    ) -> Result<MetaVideoJob, ProviderError> {
        if interval.is_zero()
            || timeout.is_zero()
            || std::time::Instant::now()
                .checked_add(interval.max(timeout))
                .is_none()
        {
            return Err(invalid("invalid video polling interval or timeout"));
        }
        tokio::time::timeout(timeout, async {
            loop {
                let job = self.get(id).await?;
                if matches!(job.status, VideoStatus::Failed | VideoStatus::Completed) {
                    return Ok(job);
                }
                tokio::time::sleep(interval).await;
            }
        })
        .await
        .map_err(|_| malformed("video wait timed out, resume with the same id"))?
    }

    /// Download the completed MP4 (up to 256 MiB).
    /// # Errors
    /// Rejects invalid ids, failed downloads and malformed media.
    pub async fn download(&self, id: &str) -> Result<Vec<u8>, ProviderError> {
        if !valid_id(id) {
            return Err(invalid("invalid video id"));
        }
        self.video(&format!("/videos/{id}/content"), None, true)
            .await
    }
}

impl VideoJob for MetaVideoJob {
    fn id(&self) -> &str {
        &self.id
    }
    fn status(&self) -> VideoStatus {
        self.status
    }
}

impl VideoGenerationProvider for MetaMedia {
    type Request = MetaVideoRequest;
    type Job = MetaVideoJob;
    async fn create(&self, request: &Self::Request) -> Result<Self::Job, ProviderError> {
        self.create(request).await
    }
    async fn get(&self, id: &str) -> Result<Self::Job, ProviderError> {
        self.get(id).await
    }
    async fn download(&self, id: &str) -> Result<Vec<u8>, ProviderError> {
        self.download(id).await
    }
}
