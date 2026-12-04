//! Exercise the provider through a loopback endpoint without starting a player.
use axum::{Json, Router, routing::post};
use futures_util::TryStreamExt;
use roomkit::{ChannelError, voice::TtsProvider};
use roomkit_providers_elevenlabs::ElevenLabsTtsProvider;
use serde_json::Value;
use tokio::net::TcpListener;

pub(super) async fn check() -> Result<(), ChannelError> {
    const SAMPLES: [u8; 4] = [1, 0, 2, 0];
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let config = super::speaker_config("offline".into(), None);
    let mut provider = ElevenLabsTtsProvider::new(config)?;
    provider.point_at(listener.local_addr()?)?;
    let route = "/v1/text-to-speech/{voice}/stream";
    let app = Router::new().route(
        route,
        post(|Json(body): Json<Value>| async move {
            match body.get("model_id").and_then(Value::as_str) {
                Some("eleven_v4_turbo") => Ok(SAMPLES.to_vec()),
                _ => Err(axum::http::StatusCode::BAD_REQUEST),
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut stream = provider.synthesize_stream("Hello", None, None);
    let mut bytes = Vec::new();
    let mut ended = false;
    while let Some(chunk) = stream.try_next().await? {
        if ended || chunk.format != "pcm_s16le" || chunk.sample_rate != 16000 || chunk.channels != 1
        {
            return Err("unexpected PCM stream".into());
        }
        bytes.extend_from_slice(&chunk.data);
        ended = chunk.is_final;
    }
    server.abort();
    if !ended || bytes != SAMPLES {
        return Err("incomplete PCM stream".into());
    }
    Ok(())
}
