//! The Telnyx SMS provider of `RoomKit` Providers, to come: Python's
//! `TelnyxSMSProvider` ported to Rust. For now the crate holds the cases
//! captured on `RoomKit`'s Python provider that the port is held to, in
//! `tests/fixtures`: what it sends of a message and what it gives
//! (`python_telnyx_sms_cases.json`), what its signature check decides
//! (`python_telnyx_sms_signature_cases.json`), and what its webhook parser
//! and the readers of `WebhookMeta` make of a payload
//! (`python_telnyx_sms_inbound_cases.json`).

#![forbid(unsafe_code)]
