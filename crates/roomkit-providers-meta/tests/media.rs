//! Resumable jobs are safe to query through the provider-neutral interface.
use axum::{Json, Router, routing::get};
use futures_util::TryStreamExt;
use roomkit::ChannelError;
use roomkit_providers_meta::{
    MediaInput, MetaMedia, MetaVideoRequest, VideoGenerationProvider, VideoJob, VideoReference,
    VideoStatus,
};
use serde_json::json;
use std::time::Duration;
use tokio::net::TcpListener;

async fn resume<P: VideoGenerationProvider>(provider: &P) -> Result<(), ChannelError> {
    let job = provider.get("video_a").await?;
    assert_eq!(job.id(), "video_a");
    assert_eq!(job.status(), VideoStatus::InProgress);
    Ok(())
}

#[tokio::test]
async fn timed_out_jobs_are_resumable_and_wrong_ids_are_refused() -> Result<(), ChannelError> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}/v1", listener.local_addr()?);
    let app = Router::new().route(
        "/v1/videos/{id}",
        get(|| async { Json(json!({"id":"video_a","status":"in_progress","progress":0})) }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await });
    let provider = MetaMedia::with_endpoint("test-key".into(), &base, Duration::from_secs(5))?;
    let timeout = provider
        .wait(
            "video_a",
            Duration::from_secs(10),
            Duration::from_millis(100),
        )
        .await;
    assert!(timeout.unwrap_err().to_string().contains("timed out"));
    resume(&provider).await?;
    assert!(provider.get("another_id").await.is_err());
    task.abort();
    Ok(())
}

#[tokio::test]
async fn invalid_input_is_refused_locally() -> Result<(), ChannelError> {
    for url in [
        "http://example.org",
        "https://user:secret@example.org",
        "https://example.org/?key=secret",
    ] {
        assert!(MetaMedia::with_endpoint("key".into(), url, Duration::from_secs(1)).is_err());
    }
    let provider = MetaMedia::with_endpoint(
        "test-key".into(),
        "http://127.0.0.1:1/v1",
        Duration::from_secs(1),
    )?;
    let request = MetaVideoRequest {
        prompt: "secret".into(),
        ..Default::default()
    };
    assert!(!format!("{request:?}").contains("secret"));
    for req in [
        MetaVideoRequest {
            duration: 3,
            ..request.clone()
        },
        MetaVideoRequest {
            duration: 31,
            ..request.clone()
        },
        MetaVideoRequest {
            ratio: "2:1".into(),
            ..request.clone()
        },
        MetaVideoRequest {
            safety_identifier: Some("x".repeat(65)),
            ..request.clone()
        },
        MetaVideoRequest {
            reference_images: vec![VideoReference::FileId("file_a".into()); 21],
            ..request.clone()
        },
        MetaVideoRequest {
            previous_video: Some(VideoReference::ImageUrl("https://example.org".into())),
            ..request
        },
    ] {
        assert!(provider.create(&req).await.unwrap_err().before_request);
    }
    assert!(provider.download("../a").await.unwrap_err().before_request);
    let err = provider
        .stream("sam-3.1", "bird", &[MediaInput::ImageUrl("bad".into())])
        .try_next()
        .await
        .unwrap_err();
    assert!(err.before_request);
    Ok(())
}
