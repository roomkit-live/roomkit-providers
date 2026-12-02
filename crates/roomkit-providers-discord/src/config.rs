//! What a Discord bot is configured with: Python's `DiscordConfig`.

use std::fmt;

use twilight_gateway::Intents;

/// What a Discord bot and its gateway are configured with: Python's
/// `DiscordConfig`, the same names and the same defaults.
///
/// ```
/// use roomkit_providers_discord::DiscordConfig;
///
/// let config = DiscordConfig {
///     ignore_bots: false,
///     ..DiscordConfig::new("bot-token")
/// };
/// assert!(config.intents_message_content);
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct DiscordConfig {
    /// The bot's token: a secret, which no `Debug` form shows.
    pub bot_token: String,
    /// Whether the gateway asks Discord for the text of the messages it
    /// reads (the privileged `MESSAGE_CONTENT` intent, which the bot's
    /// application must be granted): `true` by default.
    pub intents_message_content: bool,
    /// Whether the messages of other bots are left out: `true` by default.
    /// The bot's own messages always are.
    pub ignore_bots: bool,
}

impl DiscordConfig {
    /// The configuration of the bot whose token is `bot_token`, with the
    /// defaults of the rest.
    pub fn new(bot_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            intents_message_content: true,
            ignore_bots: true,
        }
    }

    /// The intents the gateway identifies with: discord.py's
    /// `Intents.default()`, every intent but the privileged members and
    /// presences, and the message content where the configuration asks for
    /// it, as Python's source sets it.
    pub(crate) fn intents(&self) -> Intents {
        let default = Intents::GUILDS
            | Intents::GUILD_MODERATION
            | Intents::GUILD_EMOJIS_AND_STICKERS
            | Intents::GUILD_INTEGRATIONS
            | Intents::GUILD_WEBHOOKS
            | Intents::GUILD_INVITES
            | Intents::GUILD_VOICE_STATES
            | Intents::GUILD_MESSAGES
            | Intents::GUILD_MESSAGE_REACTIONS
            | Intents::GUILD_MESSAGE_TYPING
            | Intents::DIRECT_MESSAGES
            | Intents::DIRECT_MESSAGE_REACTIONS
            | Intents::DIRECT_MESSAGE_TYPING
            | Intents::GUILD_SCHEDULED_EVENTS
            | Intents::AUTO_MODERATION_CONFIGURATION
            | Intents::AUTO_MODERATION_EXECUTION
            | Intents::GUILD_MESSAGE_POLLS
            | Intents::DIRECT_MESSAGE_POLLS;
        if self.intents_message_content {
            default | Intents::MESSAGE_CONTENT
        } else {
            default
        }
    }

    /// The configuration a recorded case writes: its `bot_token`, and the
    /// rest where it names them. Its `gateway`, what the fake gateway made
    /// known, is the replay's.
    #[cfg(test)]
    pub(crate) fn read(config: &serde_json::Value) -> Self {
        let flag = |name: &str, default: bool| {
            let value = config.get(name).and_then(serde_json::Value::as_bool);
            value.unwrap_or(default)
        };
        let token = config["bot_token"].as_str().unwrap_or_default();
        Self {
            intents_message_content: flag("intents_message_content", true),
            ignore_bots: flag("ignore_bots", true),
            ..Self::new(token)
        }
    }
}

impl fmt::Debug for DiscordConfig {
    /// The configuration without its token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordConfig")
            .field("bot_token", &"<hidden>")
            .field("intents_message_content", &self.intents_message_content)
            .field("ignore_bots", &self.ignore_bots)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::DiscordConfig;

    // discord.py's `Intents.default()` with and without the message content,
    // as Python's IDENTIFY carries them (the send fixture's session).
    #[test]
    fn the_intents_are_discord_py_s() {
        let config = DiscordConfig::new("token");
        assert_eq!(config.intents().bits(), 53_608_189);
        let without = DiscordConfig {
            intents_message_content: false,
            ..config
        };
        assert_eq!(without.intents().bits(), 53_575_421);
    }

    #[test]
    fn no_debug_form_shows_the_token() {
        let shown = format!("{:?}", DiscordConfig::new("secret-token"));
        assert!(!shown.contains("secret-token"), "{shown}");
    }
}
