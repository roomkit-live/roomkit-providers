# Chert iMessage

This crate handles one-to-one text for RoomKit (RFC Appendix A.19).
Choose the constructor for the line. Each uses its own origin and credentials.

| Constructor | Receive | Send |
| --- | --- | --- |
| `ChertIMessage::shared` | Poll `inbox` for a line's configured contacts | Pass the contact alias to `send` |
| `ChertIMessage::dedicated` | Pass raw bytes and the signature to `webhook` or read `events` with `next` | Pass a chat ID to `send` or start a conversation with `send_to_handle` |

Feed each `InboundMessage` into `RoomKit::process_inbound`. The channel
uses the chat ID in the event metadata for replies. The sender identifies
the author. For Shared lines, enroll every verified contact with a unique
four-digit suffix to match masked numbers.

Inspect the returned `ProviderResult` for the message ID, status and service.
Chert can accept a message before delivery. On Dedicated lines,
`message_status` can reconcile a queued send. The client does not
automatically retry an uncertain outcome.

## RoomKit integration

The Rust client and [Python binding](../../guide/chert/python.md) build
with this workspace's pinned Rust core. Registration through
`TransportProvider::imessage` also requires the new `IMessageProvider`
trait in `roomkit-rs`. Until the pin includes that trait, run this check
from the repository root with the matching checkout in `../roomkit-rs`
or set `ROOMKIT_RS_DIR` to its path.

```sh
python3 scripts/check-chert-roomkit.py
```

The check resolves the two checkouts in a temporary Cargo workspace and
sets `ROOMKIT_IMESSAGE=1` for that build. It tests a RoomKit reply against
a loopback server and runs Clippy without modifying either lockfile.
The Python binding does not need this switch.
