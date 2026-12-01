# roomkit-providers-twilio

The Twilio SMS and RCS providers of RoomKit Providers: RoomKit's Python
`TwilioSMSProvider` and `TwilioRCSProvider` in Rust. They send a room's
message through Twilio's Messages API, check the signature Twilio puts on
a webhook, and read what a webhook brings.

```rust,no_run
use roomkit_providers_twilio::{TwilioConfig, TwilioSms, TwilioVerifyOptions};

let provider = TwilioSms::new(TwilioConfig::new("AC0123", "auth-token", "+15550100"))?;

// A webhook's signature, over the URL it was posted to.
let (body, signature) = (b"From=%2B15550111&Body=Hello", "X-Twilio-Signature value");
let options = TwilioVerifyOptions {
    url: Some("https://bot.example.com/twilio/sms".to_owned()),
    ..TwilioVerifyOptions::default()
};
let trusted = provider.verify_signature(body, signature, options)?;
# Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
```

- `TwilioSms` sends a text and up to ten pictures, from the
  configuration's number or through its messaging service; the result is
  Python's, the message's sid or why it was not sent.
- `TwilioRcs` (`TwilioRcsConfig`) sends over RCS through an RCS-enabled
  messaging service, falling back to SMS unless the send says not to.
- `parse_twilio_webhook`, `parse_twilio_rcs_webhook` and
  `extract_twilio_meta` read a webhook as Python's functions of the same
  names.
- They are the core's `SmsProvider` and `RcsProvider`: an SMS or an RCS
  channel sends through them.

The crate's tests replay the cases captured on RoomKit's Python providers
(`tests/fixtures/python_twilio_{sms,rcs}*cases.json`, written by
`scripts/generate_twilio_sms_cases.py` and
`scripts/generate_twilio_rcs_cases.py`).
