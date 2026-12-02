//! The browser and the offline check open the same voice channel.
use axum::{
    Router,
    extract::{Request, State, WebSocketUpgrade, ws::WebSocket},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    model::{ChannelId, ParticipantId},
};
use roomkit_providers_openai::live::{OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_providers_websocket::{
    MAX_INBOUND_MESSAGE_BYTES, WebSocketConnection, WebSocketRealtimeTransport,
};
use roomkit_realtime::{RealtimeVoiceChannel, RealtimeVoiceChannelOptions, StartSessionOptions};
use std::{net::SocketAddr, sync::Arc};
use tokio::net::TcpListener;

#[derive(Clone)]
struct Site {
    authority: String,
    config: OpenAiLiveConfig,
    offline: bool,
}

pub(super) async fn serve(
    listener: TcpListener,
    config: OpenAiLiveConfig,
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
        .route("/ws", get(upgrade))
        .layer(middleware::from_fn_with_state(address, local_page))
        .with_state(Site {
            authority: address.to_string(),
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
        axum::http::HeaderValue::from_static("default-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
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
    let label = if site.offline {
        "Offline microphone echo"
    } else {
        "GPT-Live voice"
    };
    axum::response::Html(include_str!("index.html").replace("GPT-Live voice", label))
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
    config: OpenAiLiveConfig,
) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("voice")?;
    let channel = RealtimeVoiceChannel::new(
        id.clone(),
        Arc::new(OpenAILiveProvider::new(config)?),
        Arc::new(WebSocketRealtimeTransport::default()),
        RealtimeVoiceChannelOptions::default(),
    )?;
    kit.register_channel(channel.clone())?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let handle = Arc::new(WebSocketConnection::new(socket, headers));
    let result = channel
        .start_session(
            room.id,
            ParticipantId::new("listener")?,
            Arc::clone(&handle),
            StartSessionOptions::default(),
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
