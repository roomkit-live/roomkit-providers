# roomkit-providers-sendgrid

The SendGrid email provider of RoomKit Providers: RoomKit's Python
`SendGridProvider` in Rust. It sends a room's message through SendGrid's v3
Mail Send API (`POST /v3/mail/send`) and answers with the result Python's
provider gives.

```rust,no_run
use roomkit_providers_sendgrid::{SendGrid, SendGridConfig};

let config = SendGridConfig {
    from_name: Some("The Desk".to_owned()),
    ..SendGridConfig::new("SG.key", "desk@example.com")
};
let provider = SendGrid::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- A text is sent as `text/plain`, a rich text as `text/html`; an event with
  neither sends nothing, and its result says `empty_message`.
- The sender is the channel's, else the configuration's `from_email`.
- A refusal is a failed result in Python's words: `auth_error` (401),
  `rate_limit` (429), the message of SendGrid's first error for a 400, else
  `invalid_request`, and `http_<status>` for any other status. A request
  that got no answer in time says `timeout`.
- The base URL must be HTTPS, or plain HTTP to this machine only: the key
  rides every request.
- It is the core's `EmailProvider` (`roomkit::providers::email`): an email
  channel (`roomkit::email_channel`) sends through it, and each send writes
  how long its request took, `roomkit.delivery.send_ms`, on the kit's
  telemetry, where Python's provider writes it.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_sendgrid_email_cases.json`, written by
`make python-sendgrid-email-cases`).
