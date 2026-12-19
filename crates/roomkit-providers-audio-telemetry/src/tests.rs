use super::*;
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    routing::post,
};

use tokio::net::TcpListener;

#[tokio::test]
async fn uploads_a_single_ordered_track() {
    let (sent, mut received) = mpsc::channel(1);
    let app = Router::new().route(
        "/v1/ingest",
        post(
            move |uri: Uri, headers: HeaderMap, data: Bytes| async move {
                sent.send((uri, headers, data)).await.unwrap();
                StatusCode::OK
            },
        ),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1/ingest", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let track = AudioTelemetry::new(&endpoint, "demo", "in", 16000, 400).unwrap();
    let frame = AudioFrame::new(
        Bytes::from_static(&[0, 128, 1, 0]),
        AudioFrameOptions::default(),
    )
    .unwrap();
    assert!(track.push_frame(&frame));
    let another = track.clone();
    assert!(another.push_pcm(&[255, 127], 16000));
    track.close().await.unwrap();
    another.close().await.unwrap();
    assert!(!another.push_frame(&frame));
    assert_eq!(&frame.data[..], &[0, 128, 1, 0]);
    let (uri, headers, data) = received.recv().await.unwrap();
    assert_eq!(uri.query().unwrap(), "source=demo&track=in&offset_ms=400");
    assert_eq!(headers["content-type"], "audio/L16; rate=16000; channels=1");
    assert_eq!(&data[..], &[128, 0, 0, 1, 127, 255]);
    server.abort();
}

#[tokio::test]
async fn bad_input_stops_only_its_track() {
    for (data, rate, channels, width) in [
        (vec![0], 8000, 1, 2),
        (vec![0; 2], 8000, 2, 2),
        (vec![0; 4], 8000, 1, 3),
        (vec![0; 2], 16000, 1, 2),
        (vec![0; MAX_BYTES + 2], 8000, 1, 2),
    ] {
        let sink = AudioTelemetry::new("http://127.0.0.1:0", "s", "out", 8000, 0).unwrap();
        assert!(!sink.push(&data, rate, channels, width));
        assert!(!sink.push_pcm(&[0, 0], 8000));
        assert_eq!(sink.close().await, Err(Error::Format));
    }
    let unused = AudioTelemetry::new("http://127.0.0.1:0", "s", "in", 8000, 0).unwrap();
    unused.close().await.unwrap();
}

#[test]
fn queue_stays_bounded_even_when_the_worker_is_not_polled() {
    let (sink, _worker) =
        AudioTelemetry::prepare("http://127.0.0.1:0", "s", "in", 48000, 0).unwrap();
    for _ in 0..QUEUE {
        assert!(sink.push_pcm(&[0, 0], 48000));
    }
    assert!(!sink.push_pcm(&[0, 0], 48000));
    assert_eq!(sink.0.input.lock().unwrap().failure, Some(Error::Overflow));
}

#[test]
fn rejects_invalid_settings_before_start() {
    for (url, track, rate) in [
        ("file:///tmp", "t", 8000),
        ("http://user:secret@localhost", "t", 8000),
        ("https://localhost?source=a", "t", 8000),
        ("https://localhost", "../", 8000),
        ("https://localhost", "", 8000),
        ("https://localhost", "t", 96000),
    ] {
        assert!(matches!(
            AudioTelemetry::prepare(url, "s", track, rate, 0),
            Err(Error::Configuration)
        ));
    }
}

#[tokio::test]
async fn a_refused_stream_is_reported_at_close() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let app = Router::new().route("/", post(|| async { StatusCode::SERVICE_UNAVAILABLE }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let track = AudioTelemetry::new(&endpoint, "demo", "out", 24000, 0).unwrap();
    assert!(track.push_pcm(&[1, 0], 24000));
    assert_eq!(track.close().await, Err(Error::Status(503)));
    server.abort();
}

#[test]
fn uses_roomkit_channel_and_width_conversion() {
    for (width, channels, data, expected) in [
        (1, 1, vec![0, 127], vec![0, 0, 127, 255]),
        (2, 2, vec![4, 0, 8, 0], vec![0, 6]),
        (4, 1, i32::MAX.to_le_bytes().to_vec(), vec![127, 255]),
    ] {
        let block = Block {
            data,
            channels,
            width,
        };
        assert_eq!(block.l16(16000).unwrap(), expected);
    }
}
