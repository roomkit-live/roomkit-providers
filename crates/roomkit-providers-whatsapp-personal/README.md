# WhatsApp Personal

This experimental Rust provider links a device by QR code, loads saved contacts,
makes one-to-one voice calls and exchanges text messages. It uses the unofficial
[whatsapp-rust client](https://github.com/oxidezap/whatsapp-rust). Use a test
account and contact only consenting recipients. WhatsApp may suspend the account.

[`Session`](src/lib.rs) owns the device lock, SDK worker and audio queues. Open a
session for pairing, a single outbound operation, or a running text service.
A text service can lend a line for a call or a contact lookup. A one-off send
does not subscribe to incoming messages. Treat the QR payload, database, contact
list and transcripts as private.

For a linked device, `Session::open` with `Some(TextOptions::default())`
receives private texts including pending deliveries. Set `live_only` to
ignore texts marked offline before they enter the inbox. Set `self_chat`
to also receive notes to self from the phone or another linked device.
Only those notes set `is_from_me`. The inbox skips this device's replies
and copies of messages to other chats. `Session::read_text`
returns an `IncomingText` with the sender, chat, message ID, timestamp,
offline flag and body. The [receive-only example](../../guide/whatsapp-personal/python.md#receive-private-texts)
uses the same inbox through the Python binding.

The [Python binding and Assistant setup](../../guide/whatsapp-personal/python.md)
use this crate through the shared `roomkit-providers` package. The Rust provider builds
without Python and shares the main workspace's RTC stack with
[WebRTC](../roomkit-providers-webrtc/README.md).

## Offline tests

From the repository root, use Rust 1.95 or newer, a C compiler and CMake.

```sh
cargo test --locked -p roomkit-providers-whatsapp-personal
```

The tests exercise the SDK's in-memory client, synthetic calls, termination
acknowledgements and message delivery. They require no phone or account.
See the [integration notes](../../guide/whatsapp-personal/README.md#rtc-dependencies)
for the SDK revision and the RTC compatibility checks.
