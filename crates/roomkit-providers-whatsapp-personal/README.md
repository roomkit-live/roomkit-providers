# WhatsApp Personal

This experimental Rust provider links a device by QR code, loads saved contacts,
makes one-to-one audio and video calls and exchanges text messages. It uses the unofficial
[whatsapp-rust client](https://github.com/oxidezap/whatsapp-rust). Use a test
account and contact only consenting recipients. WhatsApp may suspend the account.

[`Session`](src/lib.rs) owns the device lock, SDK worker and audio queues. Open a
session for pairing, a single outbound operation, or a running text service.
A text service can lend a line for a call, contact lookup or group query. A one-off send
does not subscribe to incoming messages. Treat the QR payload, database, contact
list and transcripts as private.

Call `Session::read_call` on a running text session to start listening for
live one-to-one audio calls. It returns a single-use ticket and the caller's
E.164 number or WhatsApp LID. Authorize this address before passing the ticket
to `Session::answer_call`. Reading again discards the previous ticket. Offers
expire after 20 seconds. The returned line reaches `answered` only after the
media connection opens. Closing the line leaves the text service running.

## Direct video

Poll `Session::read_av_call` to receive both audio and video offers. Authorize
the caller and the offered media. The third field selects the answer method.
Use `answer_video_call(ticket)` for video and `answer_call(ticket)` for audio.
The ticket is valid only for that media type. `Session::dial_video` starts an
outgoing video call to an approved E.164 number. A voice-only poll discards
pending video offers. Group calls and upgrades from audio are unsupported.

On an answered video line, use `read` and `write` for PCM as usual.
`read_video` and `write_video` carry complete H.264 Annex B access units,
wrapping 90 kHz timestamps and RTP rotation in quarter turns. The provider
converts rotation to WhatsApp's opposite signaling direction. The encoder
supplies SPS and PPS with IDR frames. After a full outbound queue, send a
fresh IDR to resume delivery. Check `take_video_keyframe_request` for local
encoder requests and use `request_video_keyframe` to refresh the remote
picture. See the [Python echo example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/messaging/whatsapp/whatsapp_video_echo.py).

To switch accounts, finish any borrowed line (`Session::line_busy`) and
close the text session. Wait for it to finish. Start `Session::unlink`
with the expected phone number and `local_only = false`. A finished
session in the `closed` state confirms deregistration and a fresh SQLite
identity. Set `local_only = true` only with explicit consent to leave
remote device removal to the account owner.

For a linked device, `Session::open` with `Some(TextOptions::default())`
receives private texts including pending deliveries. Set `live_only` to
ignore texts marked offline before they enter the inbox. Set `offline_grace`
to treat private messages that waited offline for no longer than that as
live. Set `self_chat` to also receive notes to self from the phone or
another linked device.
The inbox skips this device's replies and copies of messages to other
private chats. `Session::read_text`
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

Set `TextOptions.groups` to receive and send group texts. Also enable
`TextOptions.own_group_messages` to receive group texts sent from the
linked account's other devices. This is independent of `self_chat`. Both
kinds of own messages set `is_from_me`. Use `is_group` to distinguish
them. The source checks the sender against the account's phone JID and
LID, excludes this device and remembers outgoing message IDs before
transmission to avoid echoes. Check `IncomingText.group_context` for
native mentions and same-group quotes.
The application's permission check should use the account and `chat_jid`.
Keep `raw_jid` as the author of the original message. To send a quoted reply
use `session.reply_text(&text.chat_jid, &text.raw_jid, &text.message_id, body)`
on the same text session and poll the returned `PendingText` as for a plain send.
Pass the same chat, sender and ID to `session.react_to_group` with an emoji,
or an empty string to remove a reaction. The original inbox entry determines
whether the author was the linked account. For typing updates, pass the
group's chat JID to `session.send_typing`.
With both `groups` and `group_media` enabled, `IncomingText::media_kind()`
identifies live photos and voice notes. After authorizing a request, call
`session.download_group_media(chat, sender, id, kind)` and poll the returned
`PendingMedia` for JPEG or mono 16 kHz PCM16LE bytes. Dropping the handle
cancels pending work. The session keeps encrypted references in its
bounded quote history and never follows a sender-provided URL.

For a live incoming private message, authorize the sender and pass the
original chat, sender and message ID to `session.react_to_private` with
an emoji or an empty string to remove it. Only recent messages read from
that session are eligible. Neither self-chat nor groups are required.

Incoming messages stay unread until `session.mark_read(chat, sender, id)`.
Call it once the host has accepted the message. It also clears the unread
badge on the account's other devices. Set `TextOptions::delivery_receipts`
to report delivery for every message this device receives, even while the
phone is offline.

For an authorized private recipient, `session.send_recording(to, active)`
updates the recording indicator. `session.send_voice_note(to, pcm, sample_rate)`
accepts up to two minutes of mono PCM16LE at 8, 12, 16, 24 or 48 kHz.
It returns a pending result for the encrypted Ogg Opus upload and message
acknowledgement. Group addresses are rejected.

Enable `TextOptions::private_media` separately to receive live one-to-one
photos and voice notes from other users. Check the account and sender
before calling `session.download_private_media(chat, sender, id, kind)`.
Private references use a separate bounded window. Self-chat, outgoing
copies, offline, disappearing and view-once attachments are excluded.
See the [Python guide](../../guide/whatsapp-personal/python.md#group-attachments)
for retention limits and a receive-only check.

The [Python binding and Assistant setup](../../guide/whatsapp-personal/python.md)
use this crate through the shared `roomkit-providers` package. The Rust provider builds
without Python and shares the main workspace's RTC stack with
[WebRTC](../roomkit-providers-webrtc/README.md).

## Where to extend a session

Keep public methods on `Session` and place each implementation with the
feature it serves. [lib.rs](src/lib.rs) connects the session to its worker,
dispatches one-shot commands and controls the lifetime of borrowed lines.

| When changing | Start in |
| --- | --- |
| Device lock, QR pairing, restoration, unlinking and SDK shutdown | [device.rs](src/device.rs) |
| Session state, QR expiry and failure codes | [status.rs](src/status.rs) |
| Audio frames, dialing, answering and media connection | [calls.rs](src/calls.rs) |
| H.264 frames, rotation and keyframe requests | [video.rs](src/video.rs) |
| Incoming offer tickets and hangup acknowledgements | [incoming.rs](src/incoming.rs) and [hangup.rs](src/hangup.rs) |
| Contacts and group queries | [contacts.rs](src/contacts.rs) and [groups.rs](src/groups.rs) |
| Public messaging methods | [text/session.rs](src/text/session.rs) |

Only a restored account can start a messaging service or take a one-shot
command. A borrowed line uses the existing client and a child cancellation
token. Closing that line leaves the parent session running.

## Where to extend messaging

One linked account shares a client across messages, chat activity, media
downloads and calls. [The text session](src/text.rs) connects these queues
before login and runs them independently. Keep changes there for queue
ownership, startup, cancellation and sharing the line.

| When changing | Start in |
| --- | --- |
| Phone numbers, linked identifiers or group addresses used across services | [address.rs](src/address.rs) |
| Which SDK events become messages, echo suppression and targets retained on read | [inbox.rs](src/text/inbox.rs) |
| Outbound validation, queueing, uploads and message acknowledgements | [outbox.rs](src/text/outbox.rs) |
| Typing, recording and pause updates | [activity.rs](src/text/activity.rs) |
| Payload formats and reply rules | [buttons](src/text/buttons.rs), [context](src/text/context.rs), [interaction](src/text/interaction.rs), [media](src/text/media.rs) and [voice](src/text/voice.rs) |

For a new message format, keep its codec and validation together. Connect
it to the inbox or outbox where needed. Keep its tests with the module and
use [session tests](src/text/tests.rs) for behavior across queues, such as
typing while an acknowledgement is pending.

## Offline tests

From the repository root, use Rust 1.95 or newer, a C compiler and CMake.

```sh
cargo test --locked -p roomkit-providers-whatsapp-personal
```

The tests exercise the SDK's in-memory client, synthetic calls, termination
acknowledgements and message delivery. They require no phone or account.
See the [integration notes](../../guide/whatsapp-personal/README.md#rtc-dependencies)
for the SDK revision and the RTC compatibility checks.
