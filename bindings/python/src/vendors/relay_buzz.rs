//! Buzz's relay part: its configuration, how its relay source and the
//! provider over it are built and driven, how an event is read, and the
//! names `RoomKit` knows it by.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_providers_buzz::{
    Buzz, BuzzConfig, BuzzEvent, BuzzReadError, BuzzRelay, BuzzReplay, BuzzTurns, RelayStatus,
    huddle_announcement_parser, parse_buzz_event, parse_buzz_reaction,
};
use roomkit_providers_client::items::{Yielder, items};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::buzz::Setup;
use crate::buzz_vendor::{BuzzVendor, Call, Events, Reading, Waiting, Warned};
use crate::sms_vendor::Keys;

/// Buzz's relay source and the provider over it.
#[derive(Debug)]
pub(crate) struct BuzzRelayVendor;

/// The configuration in the JSON form of its Python model: its private key
/// masked, which crosses apart.
#[derive(Debug, Deserialize, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Python's BuzzConfig: the same fields, each a switch of its own"
)]
pub(crate) struct Form {
    relay_url: String,
    #[serde(default)]
    private_key: String,
    ignore_own: bool,
    auto_join: bool,
    announce_presence: bool,
    auth_tag: Option<String>,
    leave_on_stop: bool,
    owner_pubkey: Option<String>,
    obey_owner_commands: bool,
}

/// Buzz's relay source as the package holds it, with what it was built of
/// and whether it hands the owner's commands on: a replay builds it again,
/// as it stands. It hands on each status it sets, each event the host's
/// own parser reads, and reads the next event once the host handled the
/// one it handed on.
#[derive(Debug)]
pub(crate) struct Held {
    relay: BuzzRelay,
    config: BuzzConfig,
    setup: Setup,
    owner_commands: AtomicBool,
}

impl Held {
    /// The source `config` configures, built as `setup` says.
    fn of(config: BuzzConfig, setup: Setup) -> Result<Self, ProviderError> {
        let channel_id = setup.channel_id.clone();
        let mut relay = BuzzRelay::new(config.clone(), channel_id, &setup.relay_channel_id)?;
        if let Some(kinds) = &setup.kinds {
            relay = relay.with_kinds(kinds.clone());
        }
        if setup.reactions {
            relay = relay.with_reactions();
        }
        if setup.own_parser {
            relay = relay.with_own_parser();
        }
        Ok(Self {
            relay: relay.with_statuses().with_logs().with_host_turns(),
            config,
            setup,
            owner_commands: AtomicBool::new(false),
        })
    }
}

/// An event of the source, in the JSON form the package reads; `None` for
/// one it does not know.
fn form_of(event: BuzzEvent) -> Option<Value> {
    let form = match event {
        BuzzEvent::Message(message) => json!({"kind": "message", "message": message}),
        BuzzEvent::Reaction(reaction) => json!({"kind": "reaction", "reaction": reaction}),
        BuzzEvent::OwnerCommand { command, event } => {
            json!({"kind": "owner_command", "command": command, "event": event})
        }
        BuzzEvent::Unparsed { event, own_pubkey } => {
            json!({"kind": "unparsed", "event": event, "own_pubkey": own_pubkey})
        }
        BuzzEvent::Status { status, error } => {
            json!({"kind": "status", "status": status_name(status), "error": error})
        }
        BuzzEvent::Logged(line) => json!({"kind": "logged", "line": line}),
        _ => return None,
    };
    Some(form)
}

/// `status` as `RoomKit`'s `SourceStatus` writes it.
const fn status_name(status: RelayStatus) -> &'static str {
    match status {
        RelayStatus::Connecting => "connecting",
        RelayStatus::Connected => "connected",
        RelayStatus::Reconnecting => "reconnecting",
        RelayStatus::Error => "error",
        RelayStatus::Stopped | _ => "stopped",
    }
}

/// What a reader raised, as `RoomKit`'s raises it: a `ValueError`.
fn refused(error: &BuzzReadError) -> ChannelError {
    ChannelError::from(RoomKitError::Value(error.to_string()))
}

impl BuzzVendor for BuzzRelayVendor {
    type Config = Form;
    type Relay = Held;
    type Provider = Buzz;

    const NAME: &'static str = "relay";
    const LABEL: &'static str = "buzz";

    fn keyed(mut config: Form, keys: &Keys) -> Form {
        config.private_key = keys
            .get("private_key")
            .cloned()
            .flatten()
            .unwrap_or_default();
        config
    }

    fn relay(config: Form, setup: Setup) -> Result<Held, ProviderError> {
        let config = BuzzConfig {
            ignore_own: config.ignore_own,
            auto_join: config.auto_join,
            announce_presence: config.announce_presence,
            auth_tag: config.auth_tag,
            leave_on_stop: config.leave_on_stop,
            owner_pubkey: config.owner_pubkey,
            obey_owner_commands: config.obey_owner_commands,
            ..BuzzConfig::new(config.relay_url, config.private_key)
        };
        Held::of(config, setup)
    }

    fn provider(relay: &Held) -> Buzz {
        Buzz::new(&relay.relay)
    }

    fn replaying(relay: &Held, script: &BuzzReplay, read: Duration) -> Result<Held, ProviderError> {
        let mut held = Held::of(relay.config.clone(), relay.setup.clone())?;
        held.relay = held.relay.replaying(script).answered_within(read)?;
        Self::owner_commands(&held, relay.owner_commands.load(Ordering::SeqCst));
        Ok(held)
    }

    fn name(relay: &Held) -> String {
        relay.relay.name()
    }

    fn pubkey(relay: &Held) -> String {
        relay.relay.pubkey()
    }

    fn status(relay: &Held) -> &'static str {
        status_name(relay.relay.status())
    }

    fn error(relay: &Held) -> Option<String> {
        relay.relay.error()
    }

    fn owner_commands(relay: &Held, handed: bool) {
        relay.owner_commands.store(handed, Ordering::SeqCst);
        relay.relay.set_owner_commands(handed);
    }

    fn start(relay: &Held) -> Result<(Events, BuzzTurns), ProviderError> {
        let mut events = relay.relay.start()?;
        let turns = events.turns().ok_or_else(|| {
            let said = "a source built for a binding hands its turns";
            ProviderError::from(said.to_owned())
        })?;
        let events: Events = Box::pin(items(move |out: Yielder<Value>| async move {
            while let Some(event) = events.recv().await {
                if let Some(form) = form_of(event) {
                    out.give(form).await;
                }
            }
        }));
        Ok((events, turns))
    }

    fn stop(relay: &Held) -> Waiting<'static, ()> {
        Box::pin(relay.relay.stopping())
    }

    fn close(relay: &Held) -> Waiting<'static, ()> {
        Box::pin(relay.relay.close())
    }

    fn close_now(relay: &Held) -> Waiting<'static, ()> {
        Box::pin(relay.relay.close_now())
    }

    fn until_handled(relay: &Held, count: usize) -> Waiting<'_, ()> {
        Box::pin(relay.relay.until_handled(count))
    }

    fn statuses_handed(relay: &Held) -> usize {
        relay.relay.statuses_handed()
    }

    fn sent<'a>(provider: &'a Buzz, call: Call<'a>) -> Waiting<'a, Result<Warned, ChannelError>> {
        match call {
            Call::Send(event, to) => Box::pin(provider.send_warned(event, to)),
            Call::SendReaction(target, emoji) => {
                Box::pin(provider.send_reaction_warned(target, emoji))
            }
            Call::RemoveReaction(reaction) => Box::pin(provider.remove_reaction_warned(reaction)),
        }
    }

    fn read(event: &Value, reading: &Reading<'_>) -> Result<Value, ChannelError> {
        let given = match reading {
            Reading::Event {
                channel_id,
                own_pubkey,
                ignore_own,
            } => {
                let read = parse_buzz_event(event, channel_id, *own_pubkey, *ignore_own);
                json!(read.map_err(|error| refused(&error))?)
            }
            Reading::Reaction => json!(parse_buzz_reaction(event)),
            Reading::Huddle {
                channel_id,
                own_pubkey,
                started_after,
            } => {
                let parser = huddle_announcement_parser((*channel_id).clone(), *started_after);
                json!(parser(event, *own_pubkey).map_err(|error| refused(&error))?)
            }
        };
        Ok(given)
    }
}
