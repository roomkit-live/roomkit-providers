//! The user's Spotify, behind an MCP server started over stdio (RFC §21.2).
use super::conversation::Role;
use roomkit::{ChannelError, model::Metadata};
use roomkit_mcp::{
    AsToolHandlerOptions, CallToolResultOptions, FromCommandOptions, McpEnvironment,
    McpToolProvider,
};
use roomkit_providers_openai::live::LiveDelegationPolicy;
use serde_json::Value;
use std::{collections::BTreeMap, env, ffi::OsString, sync::Arc, time::Duration};

/// github.com/llyfn/spotify-mcp, at a version whose code was read.
const SERVER: [&str; 3] = ["--from", "mcp-server-spotify==0.4.0", "mcp-server-spotify"];
/// What the model is offered, of the server's 50 or so tools.
const TOOLS: [&str; 8] = [
    "search",
    "play",
    "pause",
    "next_track",
    "previous_track",
    "set_volume",
    "get_currently_playing",
    "get_devices",
];
/// For the model that speaks: what the backend can do.
const CAPABILITY: &str = "Music: find and play anything on the user's Spotify, pause, skip, \
    change the volume, say what is playing.";
/// When to hand it over.
const REQUESTS: &str = "The user wants music, even vaguely, or wants it louder, quieter, changed \
    or stopped. Do not ask what or how much: the backend chooses.";
/// How to behave around it.
const MANNERS: &str = "Once music plays or obeys, say nothing more. \
    If it failed, say why in one short sentence. \
    You may hear the music itself: never answer lyrics.";
/// Added for the model that works behind it.
pub(super) const BACKEND_PROMPT: &str = " You also control the user's Spotify. \
    Act at once, without asking for confirmation. \
    To play an artist, an album or a playlist, search it with that type and a limit of 3, then \
    call play with context_uri \"spotify:<type>:<ID>\". To play a song, search the type track, \
    then call play with uris [\"spotify:track:<ID>\"]. Use only IDs a tool returned. \
    If play fails because no device is active, call get_devices and play again with a device_id. \
    If there is no device, answer that Spotify must first be opened on a phone, a computer or a \
    speaker. To change the volume, read it from get_devices first. Without a \
    level, move it by 30 points, or back to 50 after it was set to the maximum. Never ask which. \
    Answer in one short sentence.";

/// The server of the user's Spotify application, when the environment names one.
///
/// It is given nothing else of this process's environment: it never sees the OpenAI key.
pub(super) fn server() -> Result<Option<McpToolProvider>, ChannelError> {
    const CREDENTIALS: [&str; 2] = ["SPOTIFY_CLIENT_ID", "SPOTIFY_CLIENT_SECRET"];
    let mut environment: BTreeMap<OsString, OsString> = CREDENTIALS
        .iter()
        .filter_map(|name| Some(((*name).into(), env::var_os(name)?)))
        .filter(|(_, value): &(OsString, OsString)| !value.is_empty())
        .collect();
    if environment.is_empty() {
        return Ok(None);
    }
    if environment.len() < CREDENTIALS.len() {
        return Err(format!("set both {}, or neither", CREDENTIALS.join(" and ")).into());
    }
    if let Some(uri) = env::var_os("SPOTIFY_REDIRECT_URI") {
        environment.insert("SPOTIFY_REDIRECT_URI".into(), uri);
    }
    Ok(Some(McpToolProvider::from_command(
        "uvx",
        FromCommandOptions {
            args: SERVER.map(OsString::from).into(),
            env: Some(McpEnvironment::new(environment)),
            tool_filter: Some(Arc::new(|name| TOOLS.contains(&name))),
            label: Some("spotify".into()),
            // The first start downloads the server.
            connect_timeout: Duration::from_secs(120),
            ..FromCommandOptions::default()
        },
    )?))
}

/// Start the server and say where music can play. The first call opens a browser for the user to sign in,
/// which must not happen in the middle of a conversation.
pub(super) async fn sign_in(server: &McpToolProvider) -> Result<String, ChannelError> {
    let options = CallToolResultOptions {
        timeout: Duration::from_secs(150),
    };
    server.connect().await?;
    let result = server
        .call_tool_result("get_devices", Metadata::new(), options)
        .await?;
    let text = result
        .get("content")
        .and_then(|content| content.pointer("/0/text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if result.get("isError") == Some(&Value::Bool(true)) {
        return Err(format!("Spotify refused: {text}").into());
    }
    Ok(text.to_owned())
}

/// Give the assistant these tools, and tell the model that speaks about them.
pub(super) fn add_to(
    role: &mut Role,
    policy: &mut LiveDelegationPolicy,
    server: &McpToolProvider,
) -> Result<(), ChannelError> {
    policy
        .backend_tools
        .get_or_insert_default()
        .push(CAPABILITY.into());
    policy.delegate_when.push(REQUESTS.into());
    policy.guidance = Some(MANNERS.into());
    let tools = server.get_tools_as_dicts()?;
    role.tools
        .extend(tools.into_iter().map(|tool| serde_json::json!(tool)));
    role.tool_handler = Some(server.as_tool_handler(AsToolHandlerOptions::default())?);
    Ok(())
}
