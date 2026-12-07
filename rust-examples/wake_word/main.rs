//! Say a phrase to open a GPT-Live call, with no model listening in the cloud
//! before it (RFC §12.12).
//!
//! The microphone belongs to a capture source. Between calls, RoomKit's
//! `WakeWordListener` runs the local Kroko recognizer on it and nothing leaves
//! the machine. Once the phrase is heard, the recognizer is detached and the
//! session replays the microphone from just before the phrase: a request said
//! in the same breath reaches GPT-Live whole. The call ends when the caller is
//! done, and the recognizer listens again.
//!
//! ```sh
//! python -m roomkit.local_models download zipformer-fr-kroko-2025-08-06
//! OPENAI_API_KEY=... cargo run --release -p roomkit-providers-examples \
//!     --features webrtc-aec,sherpa-onnx --example wake_word -- "salut marcel"
//! ```
//!
//! Add `--mock` to hear the replayed audio from a local echo, without a key.
//!
//! # Music
//!
//! Set `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET` as well and say "salut marcel,
//! je veux écouter Nirvana". The assistant then has tools of a Spotify MCP server
//! (RFC §21.2), and the call ends as soon as the music obeys, so GPT-Live does not
//! stay to listen to it.
//!
//! Create the application at <https://developer.spotify.com/dashboard> with the Web
//! API and the redirect URI `http://127.0.0.1:8888/callback`, or set
//! `SPOTIFY_REDIRECT_URI` to the one you registered. Its owner needs Spotify Premium. The server runs with `uvx` (<https://docs.astral.sh/uv>), opens a
//! browser to sign in the first time, and keeps its tokens in `~/.spotify-mcp`.
//! Open Spotify on the device that should play.
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line example says when to speak and what was heard"
)]
mod conversation;
#[cfg(test)]
mod conversation_tests;
mod ear;
#[path = "../gpt_live/headset.rs"]
#[expect(dead_code, reason = "this example does not wait for Ctrl-C to hang up")]
mod headset;
#[path = "../gpt_live/hosted.rs"]
mod hosted;
#[path = "../gpt_live/mock.rs"]
mod mock;
mod spotify;

use conversation::{Assistant, Role};
use ear::Ear;
use roomkit::ChannelError;
use roomkit_mcp::McpToolProvider;
use roomkit_providers_openai::live::{OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_realtime::RealtimeVoiceChannelOptions;
use std::{env, sync::Arc, time::Duration};

/// For the model that speaks. It has no tools: it delegates to the one that does.
const PROMPT: &str = "You are a voice assistant, woken by a phrase. \
    The first words you hear are that phrase: it addresses you, so do not comment on it. \
    If a request follows, answer it. If nothing follows, say only a short greeting and wait. \
    Speak briefly, in the user's language. \
    You cannot end the call by yourself, and saying goodbye does not end it. \
    The backend you delegate to can, with its hang_up tool. \
    As soon as the user says they are done, says goodbye or tells you to hang up, \
    delegate hanging up the call, every time, and say one very short goodbye, only once. \
    Never say the call is ending without delegating it.";
/// For the model that works behind it.
const BACKEND_PROMPT: &str = "You act for a voice assistant during a live call. \
    When the user is done, says goodbye or asks to hang up, call hang_up at once, \
    without asking for confirmation. Never call it for any other reason.";

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let (flags, phrases): (Vec<_>, Vec<_>) =
        env::args().skip(1).partition(|arg| arg.starts_with("--"));
    let phrases = ear::phrases(phrases);
    let (config, spotify) = match flags.as_slice() {
        [] => (hosted::config()?, spotify::server()?),
        [flag] if flag == "--mock" => {
            let (peer, config) = mock::endpoint().await?;
            tokio::spawn(mock::listen(peer));
            (config, None)
        }
        _ => return Err("usage: wake_word [--mock] [PHRASE ...]".into()),
    };
    let Some(server) = spotify else {
        return run(config, &phrases, None).await;
    };
    println!("Connecting to Spotify. A browser opens if you have to sign in.");
    server.connect().await?;
    // Ctrl-C does not reach the server, in a process group of its own.
    let result = tokio::select! {
        result = run(config, &phrases, Some(&server)) => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
    };
    server.close().await;
    result
}

async fn run(
    mut config: OpenAiLiveConfig,
    phrases: &[String],
    spotify: Option<&McpToolProvider>,
) -> Result<(), ChannelError> {
    let mut role = Role {
        prompt: PROMPT.into(),
        ..Role::default()
    };
    let mut backend_prompt = BACKEND_PROMPT.to_owned();
    if let Some(server) = spotify {
        println!("{}", spotify::sign_in(server).await?);
        spotify::add_to(&mut role, server)?;
        backend_prompt.push_str(spotify::BACKEND_PROMPT);
    }
    config.delegation.instructions = Some(backend_prompt);
    config.delegation.reasoning_effort = Some("low".into());

    let audio = headset::audio_options()?;
    let ear = Ear::new(&audio, phrases)?;
    let assistant = Assistant::new(
        Arc::new(OpenAILiveProvider::new(config)?),
        ear.transport(audio)?,
        RealtimeVoiceChannelOptions {
            tool_timeout_seconds: Some(Duration::from_secs(30)),
            ..headset::voice_options()
        },
        role,
    )
    .await?;
    let result = ear.serve(&assistant).await;
    assistant.close().await?;
    result
}
