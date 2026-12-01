# roomkit-providers-telnyx

The Telnyx SMS and RCS providers of RoomKit Providers: RoomKit's Python
`TelnyxSMSProvider` and `TelnyxRCSProvider` in Rust. They send a room's
message through Telnyx's Messages API, check the Ed25519 signature Telnyx
puts on a webhook, and read what a webhook brings.

```rust,no_run
use roomkit_providers_telnyx::{TelnyxConfig, TelnyxSms, TelnyxSmsOptions};

let options = TelnyxSmsOptions {
    // The public key a webhook's signature is checked with.
    public_key: Some("base64-public-key".to_owned()),
    ..TelnyxSmsOptions::default()
};
let provider = TelnyxSms::new(TelnyxConfig::new("KEY0123", "+15550100"), options)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- `TelnyxSms` sends a text and its pictures, from the configuration's
  number unless the send names another, through its messaging profile when
  it names one; the result is Python's, the message's id or why it was not
  sent.
- `verify_signature` checks the signature and that its timestamp is
  recent, as Python's does.
- `TelnyxRcs` (`TelnyxRcsConfig`) sends over RCS as the configuration's
  agent, falling back to SMS unless the send says not to, and says whether
  a number takes RCS.
- `parse_telnyx_webhook`, `parse_telnyx_rcs_webhook` and
  `extract_telnyx_meta` read a webhook as Python's functions of the same
  names.

The crate's tests replay the cases captured on RoomKit's Python providers
(`tests/fixtures/python_telnyx_{sms,rcs}*cases.json`, written by
`scripts/generate_telnyx_sms_cases.py` and
`scripts/generate_telnyx_rcs_cases.py`).
