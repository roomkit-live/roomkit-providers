//! The testing wheel may direct a provider at a loopback fixture.
use std::net::SocketAddr;

pub(super) fn direct<T>(
    mut tts: T,
    config: &str,
    redirect: fn(&mut T, SocketAddr) -> Result<(), roomkit::ChannelError>,
) -> Result<T, String> {
    let options: serde_json::Value = serde_json::from_str(config).map_err(|e| e.to_string())?;
    if let Some(peer) = options
        .get("_test_peer")
        .and_then(serde_json::Value::as_str)
    {
        redirect(&mut tts, peer.parse().map_err(|_| "invalid test address")?)
            .map_err(|e| e.to_string())?;
    }
    Ok(tts)
}
