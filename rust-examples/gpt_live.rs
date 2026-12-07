//! Run with no arguments to check two offline audio exchanges, or with
//! `--serve` (GPT-Live) or `--serve-gemini` (Gemini Live) to talk using a browser.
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
#[path = "gpt_live/headset.rs"]
mod headset;
#[path = "gpt_live/hosted.rs"]
mod hosted;
#[cfg(feature = "local-audio")]
#[path = "gpt_live/local.rs"]
mod local;
#[path = "gpt_live/mock.rs"]
mod mock;
#[cfg(any(feature = "local-audio", test))]
#[path = "gpt_live/order_conversation.rs"]
mod order_conversation;
#[cfg(any(feature = "local-audio", test))]
#[path = "gpt_live/orders.rs"]
mod orders;
#[cfg(test)]
#[path = "gpt_live/orders_tests.rs"]
mod orders_tests;
#[path = "gpt_live/server.rs"]
mod server;
#[path = "gpt_live/signaling.rs"]
mod signaling;

use roomkit::ChannelError;
use std::{env, time::Duration};
use tokio::net::TcpListener;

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
                    | "--serve-gemini"
                    | "--local-gemini"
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
            return Err("usage: gpt_live [--serve | --serve-gemini | --serve-mock | --local | --local-gemini | --local-mock | --local-orders | --local-replay | --local-replay-mock]".into());
        }
    };
    #[cfg(not(feature = "local-audio"))]
    if mode.starts_with("--local") {
        return Err("build with --features local-audio to use a local headset".into());
    }
    #[cfg(feature = "local-audio")]
    if mode == "--local-orders" {
        return order_conversation::run(hosted::config()?).await;
    }
    let offline = mode.ends_with("-mock");
    let config = if offline {
        let (peer, config) = mock::endpoint().await?;
        tokio::spawn(mock::listen(peer));
        call::ProviderConfig::OpenAI(Box::new(config))
    } else if mode.ends_with("-gemini") {
        call::ProviderConfig::Gemini(call::gemini_config()?)
    } else {
        call::ProviderConfig::OpenAI(Box::new(hosted::config()?))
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
