# roomkit-providers-voicemeup

The VoiceMeUp SMS provider of RoomKit Providers: RoomKit's Python
`VoiceMeUpSMSProvider` in Rust. It sends a room's message through
VoiceMeUp's `queue_sms` API and reads what a webhook brings, the two
webhooks of a split MMS joined.

```rust,no_run
use roomkit_providers_voicemeup::{VoiceMeUpConfig, VoiceMeUpSms};

let config = VoiceMeUpConfig::new("username", "auth-token", "+15550100");
let provider = VoiceMeUpSms::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- A text longer than a part is cut into parts sent one after the other; a
  picture is sent with its caption; the result is Python's, the message's
  hash or why it was not sent.
- `parse_inbound` reads a webhook's message, and `configure_mms`
  (`ConfigureMmsOptions`) says how the two webhooks of a split MMS are
  joined; `extract_voicemeup_meta` reads what a webhook says.
- VoiceMeUp signs no webhook: as Python's, `verify_signature` fails with
  a `NotImplementedError` that says so.
- It is the core's `SmsProvider` (`roomkit::providers::sms`): an SMS
  channel (`roomkit::sms_channel`) sends through it.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_voicemeup_sms*cases.json`, written by
`scripts/generate_voicemeup_sms_cases.py`).
