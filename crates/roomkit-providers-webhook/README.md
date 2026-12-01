# roomkit-providers-webhook

The generic HTTP webhook provider of RoomKit Providers: RoomKit's Python
`WebhookHTTPProvider` in Rust. It posts a room's message as JSON to the
URL it is configured with, signs the body with HMAC-SHA256 when a secret
is set, and reads the message a caller posts to an application's
endpoint.

```rust,no_run
use roomkit_providers_webhook::{HttpProviderConfig, WebhookHttp};

let config = HttpProviderConfig {
    secret: Some("webhook-secret".to_owned()),
    headers: vec![("X-Tenant".to_owned(), "acme".to_owned())],
    ..HttpProviderConfig::new("https://hooks.example.com/roomkit")
};
let provider = WebhookHttp::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- The body is RoomKit's envelope (`recipient_id`, `channel_id`,
  `room_id`, the text as `content`, the event's `metadata`), written as
  Python's `json.dumps` writes it; `X-RoomKit-Signature` is the HMAC of
  those bytes. A `WebhookShape` sends another body or signs another way
  (`WebhookHttp::with_shape`), as a Python subclass overrides
  `build_payload` and `build_headers`.
- The URL must name a public destination: a name that resolves to this
  machine or to a private address is refused when the provider is built.
  The client resolves the name again at each send, and may be given
  another address (DNS rebinding); behind a proxy, the proxy resolves it.
  Python's provider takes a `transport=` where a host pins the connection
  to the address checked; this one has none yet (RMK-1856): give it a URL
  whose host is an address to rule rebinding out.
- Any answer of success is a delivery; its id is the answer's
  `message_id`, a number as its text. A refusal is a failed result in
  Python's words (`invalid_request`, `auth_error`, `rate_limit`,
  `http_<status>`).
- It is the core's `HttpProvider` (`roomkit::providers::http`): a webhook
  channel (`roomkit::http_channel`) sends through it, and each send writes
  `roomkit.delivery.send_ms` on the kit's telemetry.
- `parse_http_webhook` reads a caller's JSON as Python's function of the
  same name.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_webhook*cases.json`, written by
`scripts/generate_webhook_cases.py`).
