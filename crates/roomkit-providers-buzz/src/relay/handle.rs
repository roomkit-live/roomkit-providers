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
    /// reads, or the host's. Whether the source goes on; the words of what
    /// failed, the parser or the host.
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
            self.reaction(&event).await?;
            return Ok(true);
        }
        let own = self.agent.signer.public_key();
        if let Some(owner) = owner
            && let Some(command) = owner_command(&event, &own)
            && text_of(&event, "pubkey") == owner
        {
            return self
                .command(command, event, connection, owner, started_at)
                .await;
        }
        if self.setup.binding.own_parser {
            let own_pubkey = own;
            self.hand_on(BuzzEvent::Unparsed { event, own_pubkey })
                .await?;
            return Ok(true);
        }
        let parsed = (self.setup.parser)(&event, Some(&own)).map_err(|error| error.to_string())?;
        if let Some(message) = parsed {
            self.hand_on(BuzzEvent::Message(message)).await?;
            self.shared.record_message();
        }
        Ok(true)
    }

    /// Hands `event` on, and where the host takes turns, returns once it
    /// handled it, or once a stop is asked: the words of what failed, where
    /// the host failed, as Python's source fails where its parser or its
    /// emit raised.
    async fn hand_on(&self, event: BuzzEvent) -> Result<(), String> {
        if self.events.send(event).is_err() {
            return Ok(());
        }
        let Some(turns) = &self.turns else {
            return Ok(());
        };
        let mut turns = turns.lock().await;
        let failure = tokio::select! {
            handled = turns.recv() => handled.flatten(),
            () = self.stop.wait() => None,
        };
        failure.map_or(Ok(()), Err)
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
    async fn reaction(&self, event: &Value) -> Result<(), String> {
        if !self.setup.reactions {
            return Ok(());
        }
        let own = self.agent.signer.public_key();
        if self.setup.config.ignore_own && text_of(event, "pubkey") == own {
            return Ok(());
        }
        let Some(mut reaction) = parse_buzz_reaction(event) else {
            return Ok(());
        };
        reaction.channel_id = Some(self.setup.relay_channel_id.clone());
        self.hand_on(BuzzEvent::Reaction(reaction)).await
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
    ) -> Result<bool, String> {
        let channel = &self.setup.channel_id;
        if int_of(&event, "created_at").unwrap_or(0) < started_at {
            tracing::info!(%channel, command, "Ignoring stale owner command, issued before this start");
            return Ok(true);
        }
        let owner = owner.get(..8).unwrap_or_default();
        tracing::info!(%channel, command, owner, "Buzz owner command");
        if self.shared.owner_commands() {
            let command = command.to_owned();
            self.hand_on(BuzzEvent::OwnerCommand { command, event })
                .await?;
            return Ok(true);
        }
        if command != "shutdown" {
            return Ok(true);
        }
        self.stop.ask();
        self.shared.stopped_untold();
        self.goodbye(connection, false).await;
        Ok(false)
    }
}
