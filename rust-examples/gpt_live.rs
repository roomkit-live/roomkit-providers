//! Run with no arguments to check two offline audio exchanges, or with
//! `--serve` to talk to OpenAI in a browser using a headset.
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line example reports its address, checks and errors"
)]
#[path = "gpt_live/call.rs"]
mod call;
#[path = "gpt_live/check.rs"]
mod check;
#[cfg(feature = "local-audio")]
#[path = "gpt_live/local.rs"]
mod local;
#[path = "gpt_live/mock.rs"]
mod mock;
#[cfg(any(feature = "local-audio", test))]
#[path = "gpt_live/orders.rs"]
mod orders;
#[path = "gpt_live/server.rs"]
mod server;

use roomkit::ChannelError;
use roomkit_providers_openai::live::{HostedReasoning, OpenAiLiveConfig};
use std::{env, time::Duration};
use tokio::net::TcpListener;

fn hosted() -> Result<OpenAiLiveConfig, ChannelError> {
    let key = env::var("OPENAI_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or("set OPENAI_API_KEY in the server environment before starting the call")?;
    let backend = env::var("OPENAI_REASONING_MODEL").unwrap_or_else(|_| "gpt-5.6-terra".to_owned());
    let mut config = OpenAiLiveConfig::hosted(key, HostedReasoning::new(backend));
    if let Ok(model) = env::var("OPENAI_LIVE_MODEL") {
        config.model = model;
    }
    Ok(config)
}
#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let args: Vec<_> = env::args().skip(1).collect();
    let mode = match args.as_slice() {
        [] => {
            tokio::time::timeout(Duration::from_secs(15), check::two_turns()).await??;
            println!(
                "Two offline PCM exchanges passed on one session; GPT-Live acknowledged hangup."
            );
            return Ok(());
        }
        [mode]
            if matches!(
                mode.as_str(),
                "--serve"
                    | "--serve-mock"
                    | "--local"
                    | "--local-mock"
                    | "--local-orders"
                    | "--local-replay"
                    | "--local-replay-mock"
            ) =>
        {
            mode
        }
        _ => {
            return Err("usage: gpt_live [--serve | --serve-mock | --local | --local-mock | --local-orders | --local-replay | --local-replay-mock]".into());
        }
    };
    #[cfg(not(feature = "local-audio"))]
    if mode.starts_with("--local") {
        return Err("build with --features local-audio to use a local headset".into());
    }
    let offline = mode.ends_with("-mock");
    let config = if offline {
        let (peer, config) = mock::endpoint().await?;
        tokio::spawn(mock::listen(peer));
        config
    } else {
        hosted()?
    };
    #[cfg(feature = "local-audio")]
    if mode.starts_with("--local") {
        return local::run(config, mode).await;
    }
    let listener = TcpListener::bind(("127.0.0.1", 8787)).await?;
    println!(
        "Open http://{}/ and allow microphone access. Press Ctrl-C to stop.",
        listener.local_addr()?
    );
    if offline {
        println!("Offline echo. You will hear your own microphone.");
    }
    tokio::select! {
        result = server::serve(listener, config, offline) => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
    }
}
