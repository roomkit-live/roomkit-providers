# WhatsApp Personal

This experimental Rust provider links a device by QR code, loads saved contacts,
makes one-to-one voice calls and exchanges text messages. It uses the unofficial
[whatsapp-rust client](https://github.com/oxidezap/whatsapp-rust). Use a test
account and contact only consenting recipients. WhatsApp may suspend the account.

[`Session`](src/lib.rs) owns the device lock, SDK worker and audio queues. Open a
session for pairing, a single outbound operation, or a running text service.
A text service can lend a line for a call, contact lookup or group query. A one-off send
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

## Group texts

On a restored session or a line from `Session::open_line`, wait for `ready`,
then call `list_groups()`. Read `groups()` once `finished()` is true.
An empty directory returns `Some(vec![])`. A failed lookup returns `None`.
Use a fresh line for `load_group_metadata(jid)` and `group_metadata()` to
request participants, administrator roles, description and announcement mode.
These operations do not enable group messaging.

Set `TextOptions.groups` to receive and send group texts. Check
`IncomingText.group_context` for native mentions and same-group quotes.
The application's permission check should use the account and `chat_jid`.
Keep `raw_jid` as the author of the original message. To send a quoted reply
use `session.reply_text(&text.chat_jid, &text.raw_jid, &text.message_id, body)`
on the same text session and poll the returned `PendingText` as for a plain send.
See the [Python guide](../../guide/whatsapp-personal/python.md#group-texts)
for retention limits and a receive-only check.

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
