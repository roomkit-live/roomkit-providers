# roomkit-providers-discord

The Discord provider of RoomKit Providers: RoomKit's Python
`DiscordBotProvider` and `DiscordGatewaySource` in Rust. The gateway
connects to Discord as the bot and hands on each message and reaction it
reads; the bot sends a room's events to Discord's channels, and its
reactions, while the gateway is connected.

```rust,no_run
use futures_util::StreamExt as _;
use roomkit_core::model::ChannelId;
use roomkit_providers_discord::{DiscordBot, DiscordConfig, DiscordEvent, DiscordGateway};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
let config = DiscordConfig::new(std::env::var("DISCORD_BOT_TOKEN")?);
let gateway = DiscordGateway::new(config, ChannelId::new("discord")?);
let provider = DiscordBot::new(&gateway)?;
let mut events = gateway.start()?;
while let Some(event) = events.next().await {
    match event {
        DiscordEvent::Message(message) => { /* kit.process_inbound(message) */ }
        DiscordEvent::Reaction(reaction) => { /* Python's on_event */ }
        _ => {}
    }
}
# drop(provider);
# Ok(())
# }
```

- The gateway runs on `twilight-gateway`, which identifies, beats, resumes
  and connects again; it reads each dispatch as discord.py reads it, and
  keeps the guilds' channels and threads it makes known.
- A message is read as Python's `parse_discord_message`; a reaction is the
  dict Python's source hands `on_event`, the bot's own dropped. A gateway
  `with_own_parser()` hands each message unparsed instead, for the host's
  own parser (Python's `parser`): a `DiscordMessage`, which
  `parse_discord_message` reads as Python's does.
- The bot (`DiscordProvider` of the core, named `discord`) sends on the
  shared client, with discord.py's rate limits and tries, a `data:` URI as
  a file, a rich message as an embed, a reply with its reference. A
  request that got no answer is a failed send, as Python's, in aiohttp's
  words where the client tells the failure apart (a connection lost or
  reset, a body cut after its head by a close, a timeout). Two are said in
  the client's words, differences of words kept (the requests sent are
  the same): a connection that cannot be made, and a body cut after its
  head by a reset, of which aiohttp joins the cut's words to the reset's.

The crate's tests replay the cases captured on RoomKit's Python provider
and source (`tests/fixtures`, written by `scripts/generate_discord_cases.py`)
against a local fake of Discord's REST API and of its gateway.
