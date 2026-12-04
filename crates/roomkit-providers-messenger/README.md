# roomkit-providers-messenger

The Facebook Messenger provider of RoomKit Providers: RoomKit's Python
`FacebookMessengerProvider` in Rust. It sends a room's message to a
Messenger user through the Messenger Platform's Send API, checks the
signature Facebook puts on a webhook, and reads the messages a webhook
brings.

```rust,no_run
use roomkit_providers_messenger::{FacebookMessenger, MessengerConfig};

let config = MessengerConfig {
    app_secret: Some("app-secret".to_owned()),
    ..MessengerConfig::new("page-access-token")
};
let provider = FacebookMessenger::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- A Send API message carries a text or an attachment, never both: a
  content's body is sent as a text; a media as an attachment of the type
  its MIME type names (`image`, `video`, `audio`, else `file`), linked by
  its URL or, for a `data:` URI, its bytes uploaded as `filedata`, its
  caption the text after it; a composite part by part, in order. The
  result names the first message. A content with nothing to send (a
  location) sends nothing, as Python's does.
- A refusal is a failed result in Python's words, the Graph API's error
  read as Python reads it (`graph_<code>` and its message).
- `verify_signature` checks `X-Hub-Signature-256` with the app secret;
  `parse_messenger_webhook` reads a webhook's messages as Python's
  function of the same name.
- It is the core's `MessengerProvider` (`roomkit::providers::messenger`):
  a Messenger channel (`roomkit::messenger_channel`) sends through it,
  and each send writes `roomkit.delivery.send_ms` on the kit's telemetry.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_messenger*cases.json`, written by
`scripts/generate_messenger_cases.py`).
