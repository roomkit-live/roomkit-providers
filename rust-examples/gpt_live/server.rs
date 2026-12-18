//! The browser and the offline check open the same voice channel.
use super::call::ProviderConfig;
use axum::{
    Router,
    extract::{Request, State, WebSocketUpgrade, ws::WebSocket},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use roomkit::{ChannelError, model::ParticipantId};
use roomkit_providers_websocket::{
    MAX_INBOUND_MESSAGE_BYTES, WebSocketConnection, WebSocketRealtimeTransport,
};
use roomkit_realtime::StartSessionOptions;
use std::{net::SocketAddr, sync::Arc};
use tokio::net::TcpListener;

#[derive(Clone)]
pub(super) struct Site {
    pub(super) authority: String,
    pub(super) config: ProviderConfig,
    pub(super) signals: super::signaling::Signaling,
    offline: bool,
}

pub(super) async fn serve(
    listener: TcpListener,
    config: ProviderConfig,
    offline: bool,
) -> Result<(), ChannelError> {
    let address = listener.local_addr()?;
    if !address.ip().is_loopback() {
        return Err("the example must listen on loopback".into());
    }
    let routes = Router::new()
        .route("/", get(page))
        .route(
            "/voice.js",
            get(async || asset("text/javascript", include_str!("voice.js"))),
        )
        .route(
            "/capture.js",
            get(async || asset("text/javascript", include_str!("capture.js"))),
        )
        .route(
            "/voice.css",
            get(async || asset("text/css", include_str!("voice.css"))),
        )
        .route(
            "/webrtc.js",
            get(async || asset("text/javascript", include_str!("webrtc.js"))),
        )
        .route(
            "/webrtc/offer",
            post(super::signaling::handle).layer(axum::extract::DefaultBodyLimit::max(160 * 1024)),
        )
        .route("/ws", get(upgrade))
        .layer(middleware::from_fn_with_state(address, local_page))
        .with_state(Site {
            authority: address.to_string(),
            signals: super::signaling::Signaling::default(),
            config,
            offline,
        });
    axum::serve(listener, routes).await?;
    Ok(())
}

async fn local_page(State(address): State<SocketAddr>, request: Request, next: Next) -> Response {
    if request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        != Some(address.to_string().as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static("default-src 'self'; connect-src 'self'; media-src 'self' blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    response
}
fn asset(mime: &'static str, contents: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, mime)], contents)
}
async fn page(State(site): State<Site>) -> impl IntoResponse {
    let duplex = matches!(&site.config, ProviderConfig::Gemini(config) if config.is_duplex());
    let label = if site.offline {
        "Offline microphone echo"
    } else if matches!(site.config, ProviderConfig::Fish(_)) {
        "Fish Audio Realtime voice"
    } else if matches!(site.config, ProviderConfig::Meta(_)) {
        "Muse Realtime Voice"
    } else if duplex {
        "Gemini Live Duplex 1"
    } else if matches!(site.config, ProviderConfig::Gemini(_)) {
        "Gemini Live voice"
    } else {
        "GPT-Live voice"
    };
    let mut page = include_str!("index.html").replace("GPT-Live voice", label);
    if duplex {
        page = page.replace("<body>", "<body data-duplex>");
    }
    axum::response::Html(page)
}

async fn upgrade(
    State(site): State<Site>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Response {
    let origin = format!("http://{}", site.authority);
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(origin.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Allow a legal base64 envelope and discard oversize frames at the transport.
    socket
        .max_message_size(MAX_INBOUND_MESSAGE_BYTES)
        .max_frame_size(MAX_INBOUND_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            if let Err(error) = conversation(socket, headers, site.config).await {
                // Provider diagnostics can include arbitrary remote text. Keep it off the page.
                eprintln!("Could not complete the voice call ({error}).");
            }
        })
}

async fn conversation(
    socket: WebSocket,
    headers: HeaderMap,
    config: ProviderConfig,
) -> Result<(), ChannelError> {
    let (kit, channel, room) = super::call::room(
        config,
        Arc::new(WebSocketRealtimeTransport::default()),
        roomkit_realtime::RealtimeVoiceChannelOptions::default(),
    )
    .await?;
    let handle = Arc::new(WebSocketConnection::new(socket, headers));
    // capture.js sends 16 kHz, voice.js plays 24 kHz. Let RoomKit resample
    // microphone frames for providers like Muse that require 24 kHz input.
    let mut start = StartSessionOptions::default();
    start
        .metadata
        .insert("transport_sample_rate".into(), 16_000.into());
    start
        .metadata
        .insert("transport_output_sample_rate".into(), 24_000.into());
    let result = channel
        .start_session(
            room,
            ParticipantId::new("listener")?,
            Arc::clone(&handle),
            start,
        )
        .await;
    if let Ok(session) = &result {
        handle.closed().await;
        channel.end_session(session).await;
    }
    channel.close().await;
    kit.close().await?;
    result.map(|_| ())
}
