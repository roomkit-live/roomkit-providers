# roomkit-providers-sinch

The Sinch SMS provider of RoomKit Providers: RoomKit's Python
`SinchSMSProvider` in Rust. It sends a room's message through Sinch's XMS
batches API, checks the signature Sinch puts on a webhook, and reads what
a webhook brings.

```rust,no_run
use roomkit_providers_sinch::{SinchConfig, SinchSms};

let config = SinchConfig::new("service-plan-id", "api-token", "+15550100");
let provider = SinchSms::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- A text is sent as an SMS, pictures with their caption as an MMS, from
  the configuration's number unless the send names another.
- The result is Python's: the batch's id, or why it was not sent.
- `parse_sinch_webhook` and `extract_sinch_meta` read a webhook's message
  and what it says, as RoomKit's `WebhookMeta`, as Python's functions of
  the same names.
- It is the core's `SmsProvider` (`roomkit::providers::sms`): an SMS
  channel (`roomkit::sms_channel`) sends through it.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_sinch_sms*cases.json`, written by
`scripts/generate_sinch_sms_cases.py`).
