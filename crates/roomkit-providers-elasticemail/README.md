# roomkit-providers-elasticemail

The Elastic Email provider of RoomKit Providers: RoomKit's Python
`ElasticEmailProvider` in Rust. It sends a room's message through Elastic
Email's v2 API (`POST /v2/email/send`, a form) and answers with the result
Python's provider gives.

```rust,no_run
use roomkit_providers_elasticemail::{ElasticEmail, ElasticEmailConfig};

let config = ElasticEmailConfig {
    is_transactional: false,
    ..ElasticEmailConfig::new("key", "desk@example.com")
};
let provider = ElasticEmail::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- A text is sent as `bodyText`, a rich text as `bodyHtml`; an event with
  neither sends nothing, and its result says `empty_message`.
- The sender is the channel's, else the configuration's `from_email`.
- The answer's `success` takes the message under its transaction id; else
  the result names Elastic Email's error, or `unknown_error`.
- A refusal is a failed result in Python's words: `auth_error` (401),
  `rate_limit` (429), `invalid_request` (400), and `http_<status>` for any
  other status. A request that got no answer in time says `timeout`.
- The v2 API takes the key in the request's form, where a proxy or a
  server's log may keep it.
- The base URL must be HTTPS, or plain HTTP to this machine only.
- It is the core's `EmailProvider` (`roomkit::providers::email`): an email
  channel (`roomkit::email_channel`) sends through it, and each send writes
  how long its request took, `roomkit.delivery.send_ms`, on the kit's
  telemetry, where Python's provider writes it.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_elasticemail_email_cases.json`, written by
`make python-elasticemail-email-cases`).
