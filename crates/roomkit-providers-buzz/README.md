# roomkit-providers-buzz

The Buzz provider and relay source of RoomKit Providers: a room's messages
posted to a channel of a Buzz relay (Block's chat over Nostr), and the
channel's messages, reactions and owner commands read from the relay.

```rust,no_run
use roomkit::{BuzzChannelOptions, TransportProvider, buzz_channel};
use roomkit_core::model::ChannelId;
use roomkit_providers_buzz::{Buzz, BuzzConfig, BuzzEvent, BuzzRelay};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
// BUZZ_PRIVATE_KEY, BUZZ_RELAY_URL and, where set, BUZZ_AUTH_TAG.
let config = BuzzConfig::from_env()?;
let channel_id = ChannelId::new("buzz")?;
let relay = BuzzRelay::new(config, channel_id.clone(), "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d")?
    .with_reactions();
let provider = TransportProvider::buzz(Buzz::new(&relay));
let channel = buzz_channel(channel_id, BuzzChannelOptions { provider: Some(provider) });
let mut events = relay.start()?;
while let Some(event) = events.recv().await {
    match event {
        BuzzEvent::Message(message) => println!("{}: {:?}", message.sender_id, message.content),
        BuzzEvent::Reaction(reaction) => println!("{reaction:?}"),
        _ => {}
    }
}
# drop(channel);
# Ok(())
# }
```

- `BuzzRelay` is Python's `BuzzRelaySource`: it authenticates to the relay
  (NIP-42), joins the channel as a bot, announces the agent online every 30
  seconds, and connects again after a backoff of 1 to 30 seconds. Every
  event the relay hands over is dropped unless its id and signature verify.
  It reaches the relay as Python's websockets does: through the proxy the
  environment names (`ws_proxy`, `wss_proxy`, `socks_proxy`, `https_proxy`,
  `http_proxy`, `no_proxy`), and following up to 10 redirects
  (`WEBSOCKETS_MAX_REDIRECTS`); the relay URL's user information is sent
  as its `Authorization`, and a URL that is no ASCII is written in IDNA
  as Python's codec writes it (IDNA 2003) and quoted. An `https` proxy is
  reached over TLS, a secure relay's TLS within it; a SOCKS proxy fails
  the connection, as websockets fails without `python-socks`. One
  difference: the bytes a proxy sends after its 2xx are kept for the
  tunnel, as RFC 9110 has it, where websockets drops them. Another: a
  relay's close of a code `tungstenite` does not accept (1014, or 999 on
  the wire) is read and echoed as 1002, where websockets reads 1014 and
  refuses 999 with a close of its own. A frame websockets cannot read
  fails the connection with its close, in its words (1009 past the size
  limit, 1007 for a text that is no UTF-8, 1002 for a frame that breaks
  the protocol); `tungstenite` keeps no byte of a text that is no UTF-8,
  so a character its next byte breaks is worded as an invalid start byte,
  and a fragmented text's close carries no reason. And `tungstenite`
  offers no extension, where websockets offers compression
  (`permessage-deflate; client_max_window_bits`): a relay that compresses
  talks compressed to RoomKit's source and plain to this one, and a
  message past the 1 MiB limit is closed on in other words: this one
  names the size of the plain frame (`frame with <size> bytes exceeds
  limit of 1048576 bytes`), where websockets names the size of the
  compressed frame past the limit, and no size where only the message
  it decompresses is past it (`frame exceeds limit of 1048576 bytes`).
  The captured cases are plain to both: their fake relay agrees to no
  extension. The source's errors and the configuration's `Debug` leave
  out the user information of the relay URL and of the proxy.
  `tungstenite` logs the upgrade request at TRACE, its `Authorization`
  included, as websockets logs it at DEBUG: where the relay URL carries
  credentials, keep `tungstenite` above TRACE.
- `Buzz` is Python's `BuzzProvider`: it posts through the relay's HTTP
  bridge (`POST /events`, NIP-98), as the source's agent. A proxy variable
  httpx refuses fails each post in httpx's words as RoomKit's provider
  gives them, the piece of the URL they name written `'***'`; one httpx
  takes is posted through as httpx writes it again, a port in its number
  (`+3128`) and a name in IDNA.
- The events are built, signed and verified by Block's `buzz-sdk` and
  `buzz-core`, at the revision buzzkit pins.

Both are held to the cases captured on RoomKit's Python provider and source,
in `tests/fixtures`.
