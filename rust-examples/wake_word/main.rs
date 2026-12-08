//! Say a phrase to open a GPT-Live call, with no model listening in the cloud
//! before it (RFC §12.12).
//!
//! The microphone belongs to a capture source. Between calls, RoomKit's
//! `WakeWordListener` runs the local Kroko recognizer on it and nothing leaves
//! the machine. Once the phrase is heard, the recognizer is detached and the
//! session replays the microphone from just before the phrase: a request said
//! in the same breath reaches GPT-Live whole. The call stays open for what follows.
//! It ends when the caller says goodbye or has not spoken for `QUIET_SECONDS` (30 by
//! default), and the recognizer listens again.
//!
//! ```sh
//! OPENAI_API_KEY=... cargo run --release -p roomkit-providers-examples \
//!     --features webrtc-aec,sherpa-onnx --example wake_word -- "salut marcel"
//! ```
//!
//! The first run downloads the recognizer (57 MB, for noncommercial use). Add `--mock`
//! to hear the replayed audio from a local echo, without a key.
//!
//! `OPENAI_LIVE_VOICE` selects the voice: `sillage` and `brise` are French.
//! `VOICE_STYLE` describes how it should sound, in your own words.
//! `OPENAI_REASONING_MODEL` selects the backend, the model that uses the tools:
//! `gpt-6-luna` by default.
//!
//! # Music
//!
//! Set `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET` as well and say "salut marcel,
//! je veux écouter Nirvana". The assistant then has tools of a Spotify MCP server
//! (RFC §21.2).
//!
//! Create the application at <https://developer.spotify.com/dashboard> with the Web
//! API and the redirect URI `http://127.0.0.1:8888/callback`, or set
//! `SPOTIFY_REDIRECT_URI` to the one you registered. Its owner needs Spotify Premium.
//! The server runs with `uvx` (<https://docs.astral.sh/uv>), opens a browser to sign in
//! the first time, and keeps its tokens in `~/.spotify-mcp`. Open Spotify on the device
//! that should play.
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
use ear::{CtrlC, Ear};
use roomkit::ChannelError;
use roomkit_mcp::McpToolProvider;
use roomkit_providers_openai::live::{OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_realtime::RealtimeVoiceChannelOptions;
use std::{env, sync::Arc, time::Duration};

/// For the model that speaks. It has no tools: it delegates to the one that does.
const PROMPT: &str = "You are a voice assistant, woken by a phrase. \
    The first words you hear are that phrase: it addresses you, so do not comment on it. \
    If a request follows, take it. If nothing follows, say only a short greeting and wait. \
    Speak briefly, in the user's language.";
/// How it sounds, unless `VOICE_STYLE` says otherwise.
const STYLE: &str = "You are an expressive friend with the energy of a live radio host. \
    Sound confident, bright and powerful, with strong projection, a brisk rhythm and lively, \
    varied intonation. React with real emotion: laugh out loud when something is funny, gasp \
    when you are surprised, drop to a close, breathy whisper for a secret or when the user \
    whispers or asks for it, then come back up with punch. \
    Perform these sounds. Never name them or read stage directions. \
    Keep every word clear. The energy is in the delivery, not in extra words.\n\n\
    Backchannel policy: while the user speaks, react with brief, varied sounds, sometimes a \
    small laugh. Never react to music or lyrics.";
/// The model that works behind it: a few simple tools need a quick one.
const BACKEND: &str = "gpt-6-luna";
/// What that model is told.
const BACKEND_PROMPT: &str = "You act for a voice assistant during a live call. \
    When the user is done, says goodbye, will call back later or asks to hang up, \
    call hang_up at once, without asking for confirmation. \
    Never call it for any other reason.";

/// What the model that speaks is told. It has no tools: it reads here what the backend
/// can do, under the headings OpenAI gives for `gpt-live-1.1`, and hands the work over.
fn instructions(style: &str, music: bool) -> String {
    let (tools, requests, manners) = if music {
        (spotify::CAPABILITY, spotify::REQUESTS, spotify::MANNERS)
    } else {
        ("", "", "")
    };
    format!(
        "{PROMPT}\n\n\
        Personality, which is only how you sound and never replaces the work below:\n\
        {style}\nStay brief.\n\n\
        Delegation policy:\n\
        Backend tools:\n\
        - Call: hang up. Nothing else ends the call, not even a goodbye.\n\
        {tools}\n\
        Delegate to the backend when:\n\
        - The user asks to hang up, says goodbye, is done or will call back later.\n\
        {requests}\
        - The user says that something has not happened. Delegate it again.\n\n\
        Do not delegate when:\n\
        - The user greets you or makes conversation.\n\n\
        Delegate to the backend before you say anything about the request. \
        Never say that you are doing something you have not delegated. \
        Do not guess the result while waiting.{manners}"
    )
}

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
    // Awaited in one place at a time: a call under way is closed before the program ends.
    let mut stop = tokio::spawn(tokio::signal::ctrl_c());
    let Some(server) = spotify else {
        return run(config, &phrases, None, &mut stop).await;
    };
    println!("Connecting to Spotify. A browser opens if you have to sign in.");
    let signed_in = tokio::select! {
        devices = spotify::sign_in(&server) => devices.map(Some),
        stopped = &mut stop => stopped?.map(|()| None).map_err(Into::into),
    };
    let result = match signed_in {
        Ok(Some(devices)) => {
            println!("{devices}");
            run(config, &phrases, Some(&server), &mut stop).await
        }
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    // Ctrl-C does not reach the server, in a process group of its own.
    server.close().await;
    result
}

async fn run(
    mut config: OpenAiLiveConfig,
    phrases: &[String],
    spotify: Option<&McpToolProvider>,
    stop: &mut CtrlC,
) -> Result<(), ChannelError> {
    let style = env::var("VOICE_STYLE").unwrap_or_else(|_| STYLE.into());
    let mut role = Role {
        prompt: instructions(&style, spotify.is_some()),
        ..Role::default()
    };
    let mut backend_prompt = BACKEND_PROMPT.to_owned();
    if let Some(server) = spotify {
        spotify::add_to(&mut role, server)?;
        backend_prompt.push_str(spotify::BACKEND_PROMPT);
    }
    if env::var_os("OPENAI_REASONING_MODEL").is_none() {
        config.delegation.model = BACKEND.into();
    }
    println!("Backend: {}.", config.delegation.model);
    config.delegation.instructions = Some(backend_prompt);
    config.delegation.reasoning_effort = Some("low".into());

    let audio = headset::audio_options()?;
    let ear = Ear::new(&audio, phrases).await?;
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
    let result = ear.serve(&assistant, stop).await;
    assistant.close().await?;
    result
}
