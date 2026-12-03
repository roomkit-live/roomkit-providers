//! What a started source does with each event of its subscription:
//! Python's loop body, its `_verified`, `_dispatch_reaction` and
//! `_handle_owner_command`.

use serde_json::Value;

use super::connection::Connection;
use super::run::Runner;
use crate::BuzzEvent;
use crate::events::verifies;
use crate::json::{int_of, is_kind, text_of};
use crate::owner::owner_command;
use crate::readers::{KIND_DELETION, KIND_REACTION, parse_buzz_reaction};

impl Runner {
    /// What an event of the subscription is: dropped where it does not
    /// verify, a reaction, an owner's command, else a message the parser
    /// reads. Whether the source goes on.
    pub(super) async fn handle(
        &self,
        event: Value,
        connection: &Connection,
        owner: Option<&str>,
        started_at: i64,
    ) -> Result<bool, String> {
        let Some(event) = self.verified(event) else {
            return Ok(true);
        };
        if is_kind(&event, KIND_REACTION) || is_kind(&event, KIND_DELETION) {
            self.reaction(&event);
            return Ok(true);
        }
        let own = self.agent.signer.public_key();
        if let Some(owner) = owner
            && let Some(command) = owner_command(&event, &own)
            && text_of(&event, "pubkey") == owner
        {
            return Ok(self
                .command(command, event, connection, owner, started_at)
                .await);
        }
        let parsed = (self.setup.parser)(&event, Some(&own)).map_err(|error| error.to_string())?;
        if let Some(message) = parsed {
            drop(self.events.send(BuzzEvent::Message(message)));
            self.shared.record_message();
        }
        Ok(true)
    }

    /// `event` as NIP-01 writes it, where its id and signature verify:
    /// Python's `_verified`, its id, author and signature in lowercase.
    fn verified(&self, mut event: Value) -> Option<Value> {
        if !verifies(&event) {
            let id = text_of(&event, "id");
            let id: String = id.chars().take(16).collect();
            let channel = &self.setup.channel_id;
            tracing::warn!(%channel, event = %id, "Buzz event does not verify, dropped");
            return None;
        }
        for name in ["id", "pubkey", "sig"] {
            if let Some(Value::String(hex)) = event.get_mut(name) {
                *hex = hex.to_lowercase();
            }
        }
        Some(event)
    }

    /// A reaction added or retracted, handed on where reactions are, unless
    /// the agent made it: Python's `_dispatch_reaction`.
    fn reaction(&self, event: &Value) {
        if !self.setup.reactions {
            return;
        }
        let own = self.agent.signer.public_key();
        if self.setup.config.ignore_own && text_of(event, "pubkey") == own {
            return;
        }
        let Some(mut reaction) = parse_buzz_reaction(event) else {
            return;
        };
        reaction.channel_id = Some(self.setup.relay_channel_id.clone());
        drop(self.events.send(BuzzEvent::Reaction(reaction)));
    }

    /// The owner's `command`, consumed: handed on where commands are, else
    /// `!shutdown` stops the source. One issued before the source started
    /// is stale, and dropped. Whether the source goes on.
    async fn command(
        &self,
        command: &'static str,
        event: Value,
        connection: &Connection,
        owner: &str,
        started_at: i64,
    ) -> bool {
        let channel = &self.setup.channel_id;
        if int_of(&event, "created_at").unwrap_or(0) < started_at {
            tracing::info!(%channel, command, "Ignoring stale owner command, issued before this start");
            return true;
        }
        let owner = owner.get(..8).unwrap_or_default();
        tracing::info!(%channel, command, owner, "Buzz owner command");
        if self.setup.owner_commands {
            let command = command.to_owned();
            drop(self.events.send(BuzzEvent::OwnerCommand { command, event }));
            return true;
        }
        if command != "shutdown" {
            return true;
        }
        self.stop.ask();
        self.shared.stopped_untold();
        self.goodbye(connection, false).await;
        false
    }
}
