//! Bearer authentication for OpenAI voice sessions.
pub(crate) use roomkit_providers_client::realtime::Socket;

pub(crate) async fn dial(url: &str, api_key: &str) -> Result<Socket, roomkit::ChannelError> {
    roomkit_providers_client::realtime::dial(
        url,
        "authorization",
        &format!("Bearer {api_key}"),
        "OpenAI",
    )
    .await
}
