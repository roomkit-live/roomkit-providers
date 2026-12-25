# WhatsApp Personal for RoomKit

WhatsApp Personal ships in `roomkit-providers`. The
[Rust provider](../../crates/roomkit-providers-whatsapp-personal/README.md)
sends and receives [text](#text-in-roomkit) and
supports one-to-one audio and [video calls](#direct-video-calls) in both directions.
RoomKit Assistant provides
QR pairing, voice calls and [outgoing private texts](#send-from-roomkit-assistant).
The [standalone listener](#receive-private-texts) exercises incoming text
independently of Assistant.
The package requires Python 3.12 or newer. Building from source requires a C
compiler, CMake and Rust 1.95 or newer (1.98 on Apple Silicon for Uzu).

[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust#disclaimer) is an
unofficial linked-device client. WhatsApp may suspend the account. Use a
dedicated test account and get the recipient's consent. Audio and transcripts
follow the voice model settings in Assistant.

## Try it in RoomKit Assistant

RoomKit Assistant 0.7.0 includes `roomkit-providers` 0.1.0a1 with its
`all` extra on CPython for Apple Silicon (macOS 26+) and Linux x86_64
(glibc 2.34+ for the wheel). Run the published app with uv.

```sh
uv run --no-project --with 'roomkit-assistant[all]==0.7.0' python -m roomkit_assistant
```

The SIP settings are independent. You can enable SIP and WhatsApp together.

1. Configure a working voice in Conversation. Open **Settings → Integrations
   → Communications**. In **Calls**, enable **Allow phone calls** and
   **Allow WhatsApp calls**. You can leave **Allow SIP calls** on too.
   In **Call tools**, enable **Call**, **Call status** and **Hang up**.
   In **Contacts**, enable **Search WhatsApp contacts** to look up names
   on the linked account when searching or requesting a call by name.
2. In **Accounts**, click **Link with QR code…**. On the test phone, open **WhatsApp → Linked
   devices → Link a device** and scan the code privately. Wait for the saved
   device suffix. Linking takes effect immediately. **Check link…** verifies a
   saved link and offers a fresh code when the previous one is no longer valid.
3. Save settings and start a new conversation. Ask the assistant to call a
   contact by name on WhatsApp and give it a question to ask. The same call
   window serves SIP and WhatsApp. It combines saved contacts and enabled
   sources, showing one row per distinct number. Edit the search to narrow
   the list or enter an international number starting with `+`.
4. Check the full number, linked account suffix, goal and agent. If both
   services are available and you did not specify one, click **Call via SIP**
   or **Call via WhatsApp** beside the number. An explicit service request
   offers only that service. Clicking **Call** approves and starts the call. Even
   a single match requires a click. **Cancel** closes the window without
   dialing. A standalone lookup offers **Choose** and never places a call.
5. On the other phone, answer and check both directions of speech. Give a short
   reply, then verify the result in the originating conversation. Also test
   hanging up before pickup and ending the call from the other phone.

New QR links identify the app as **RoomKit Assistant**. An existing entry
named `rust` can keep its previous name until paired again. Its existing link
still works.

When you approve a call, the tool returns `accepted` and the activity stays
open. Only the final `call_ended` report settles it. A voice model can be
ready while WhatsApp is still connecting. Check `connected` for the media
connection and `status` for the result. A failure before pickup includes
`connected: false`. The activity and log can also include a failure code
such as `lookup_failed` (recipient lookup) or `offer_send` (signaling).
These codes omit phone numbers and raw SDK errors. The app never retries
a call automatically.

Assistant shares the full sequence of final turns from both speakers with
the calling conversation. Its model can use the `transcript` in the report
and call status for summaries and follow-up questions. This text can be
stored in conversation history. The WhatsApp provider does not store a call transcript.

If you remove the linked device on your phone, use **Check link…** or
**Link with QR code…**. On confirmed revocation the provider resets the
old local identity once during that pairing request. A temporary connection
failure, account restriction or competing connection keeps the identity.
Calls and contact lookups never reset the device.

Disabling calls in Assistant
leaves the linked credentials on disk. The provider stores the SDK's SQLite
database and an account marker under `whatsapp-personal` in the application's
data directory. They are sensitive. The directory is restricted to the owner
on Unix. The database has no additional application-level encryption. No QR
or account secret goes into Assistant preferences. Historical message sync
is disabled. Protect the directory and never share QR screenshots or the
database in a bug report.

## Incoming audio calls

Version 0.1.0a4 adds `WhatsAppVoiceBackend.poll_incoming` and `answer`. In RoomKit
Assistant, enable **Answer my WhatsApp calls** in the dedicated assistant's
private chat settings. Only the verified owner can call. The separate
outgoing call settings apply to the personal account.

In your own application, create a fresh `WhatsAppVoiceBackend(device)` using
the **same device instance** as the running text source. Poll
`line.poll_incoming()` about every 100 ms. The first poll starts listening.
An offer returns a single caller identifier, either an E.164 number with
`+` or a WhatsApp ID ending in `@lid`. Keep the two address types distinct.
Verify it against an explicitly approved identity for this device. Never
infer a number from a LID. Ignoring the offer leaves other devices free to answer.

For an authorized caller, stop polling and call
`await line.answer(caller=caller, room_id=room_id, channel_id="phone")` directly.
The line consumes its current offer and returns an active RoomKit voice session
when media connects. A new poll, a disconnect, a different link or a delay
of 20 seconds invalidates the offer. Only one line can be in use at a time.
Use `on_call_disconnected` for peer hangup. Call `await line.close()` in
`finally` and create a new line before resuming polling. The text source stays
connected and can use `source.send_text(caller, body)` during the call.
The voice backend ignores video, group and offline offers.

## Direct video calls

`WhatsAppVideoBackend` opts in to direct video offers on the same linked
device. It also takes voice calls. Both directions use the same audio
contract as `WhatsAppVoiceBackend`. A video call has a second RoomKit session
under the call's ID, available through `line.video`. Disconnecting either
session ends the call. Group calls and mid-call upgrades are unsupported.

### Try the video echo

Use two test accounts. From the repository root, link the receiving account
in a new private directory. A local QR image opens for scanning with
**WhatsApp → Linked devices → Link a device**. Keep that window private.
Skip the first command if using an existing linked directory and stop other
processes using that directory first.

```sh
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_video_echo.py "$HOME/.roomkit-wa-video" --pair
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_video_echo.py "$HOME/.roomkit-wa-video"
```

Call the linked account from the second phone using WhatsApp video. In the
private terminal, verify the caller and type `ANSWER` within 19 seconds.
Alternatively pass `--caller` with an approved E.164 number or exact `@lid`.
The example returns the caller's own encoded pictures through an
`AudioVideoChannel`. It sends silence and opens no local camera or microphone.
Check the remote tile in portrait, rotate to landscape and back, then hang up.
The echoed picture should stay upright. The terminal reports changes in RTP
rotation and counts received pictures, IDRs and local send drops. Those counts
alone cannot confirm what the phone displayed. The program exits after one call.

### Use the backend

In an application, keep the text source running on the same `device`.
Create a fresh line per call and register the RoomKit channel before answering.
The example below assumes the host has selected `approved_caller` and
created the room identified by `room_id`.

```python
import asyncio

from roomkit import AudioVideoChannel
from roomkit_providers.whatsapp.personal import WhatsAppVideoBackend

line = WhatsAppVideoBackend(device)
channel = AudioVideoChannel("phone", backend=line)
kit.register_channel(channel)
await kit.attach_channel(room_id, "phone")

while True:
    caller = line.poll_incoming()
    if caller == approved_caller and line.incoming_video:
        break
    await asyncio.sleep(0.1)
call = await line.answer(caller=caller, room_id=room_id, channel_id="phone")
await kit.join(room_id, "phone", session=call)
camera = line.video.get_session(call.id)
```

For outgoing video, call `await line.start()` and then
`await line.dial(to_uri=number, room_id=room_id, channel_id="phone", timeout=30, video=True)`.
Omitting `video=True` places an audio call. Always `await line.close()` in a
`finally` block. The [full example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/messaging/whatsapp/whatsapp_video_echo.py)
shows the listener, media and shutdown sequence.

Use synchronous video taps and move expensive work off the event loop.
Frames carry H.264 Annex B data, `timestamp_ms` from a wrapping 90 kHz clock,
and `metadata["orientation"]` in counterclockwise quarter turns. The sync
sender copies these rotation bits to every RTP fragment. When re-encoding
pixels that have already been rotated upright, set orientation to zero. Decode the
picture to get its actual pixel dimensions. For a live stream, call
`line.video.send_video_sync(camera, frame)` or pass a paced iterator of
H.264 chunks to `await line.video.send_video(camera, chunks)`. Send a complete
picture per chunk with repeated SPS/PPS on IDRs. The queues are bounded.
Use `line.video.on_keyframe_requested(callback)` to refresh your encoder
after loss and `line.video.request_keyframe(camera)` to refresh the peer.

## Unlink a device

In development builds of Assistant, open **Communications → Configure
WhatsApp → Account & permissions**. Use **Unlink…** beside the saved number.
After confirmation, link another account with **Link with QR code…**.

In Python, finish active calls, sends and directory lookups first.
`device.line_busy` reports operations borrowing a running text source.
Stop that source before calling `await device.unlink()`. An independent
session holding the same device lock raises `BlockingIOError`.

The provider checks the selected account, asks WhatsApp to remove this
companion device and resets the local identity after confirmation.
A failed request leaves the local link available for retry. Only with
explicit consent, use `await device.unlink(local_only=True)` to reset
the device without a network request. The user must then check
**WhatsApp → Linked devices** on their phone and remove any remaining
entry. Clear account permissions in the host before pairing again.

## Send from RoomKit Assistant

In **Settings → Integrations → Communications**, link a WhatsApp Personal
test device in **Accounts**. In **Messages**, enable **Allow WhatsApp
messages** and keep **Send messages** on. Calls can stay off.
Save and open a new conversation.

Ask to send a specific text to a name or international number. The generic
`send_message` tool opens one dialog with the exact text, account and matching
numbers. Select **Send** on the intended recipient or cancel. An explicit
service choice restricts the dialog to that service. An acknowledgement means
the server accepted the text. Delivery and reading are unknown. If the result
is uncertain, check the phone before requesting another send.

Assistant uses `await device.send_text(number, body, can_send=allowed)` for
one private number with a leading `+`. The optional synchronous callback
checks authorization before opening the connection and again before sending.
This path closes the session after the attempt. It starts no text source and
forwards no incoming messages to Assistant. Replies stay in WhatsApp.

## Receive private texts

Version 0.1.0a2 adds `live_only` and `self_chat` to the WhatsApp Personal
source. Link a dedicated test device and close any other process using its
directory. On macOS, run the `--listen` example from the `roomkit-providers` root.

```sh
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_personal.py \
  "$HOME/Library/Application Support/roomkit assistant/whatsapp-personal" --listen --self-chat
```

On Linux use `"$HOME/.local/share/roomkit-assistant/whatsapp-personal"`.
Wait for the listening prompt, then open **Message yourself** on the linked
phone and type a new text. The example reports the text length. Add
`--show-text` to display the body in a private terminal. Omit `--self-chat`
to see private messages from contacts as well. Press Ctrl+C to release
the device.

The listener calls `source.start(receive)` directly. Its callback receives
a RoomKit `InboundMessage`. It creates no room, runs no agent and sends no
reply. It excludes groups, outgoing copies to other chats, messages sent
by this device and texts WhatsApp marks as offline. Filtering is local to
this device. A skipped delivery may no longer be pending the next time
the device connects.

## Try one text

Link a dedicated test device as above. Stop other clients using that device
directory before starting this separate process. From the `roomkit-providers` root
on macOS, run the following command for an Assistant link.

```sh
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_personal.py \
  "$HOME/Library/Application Support/roomkit assistant/whatsapp-personal" --self-chat
```

On Linux the default directory is `~/.local/share/roomkit-assistant/whatsapp-personal`.
With `--self-chat`, the [example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/messaging/whatsapp/whatsapp_personal.py) uses the
linked account as the recipient. Enter a message and type `SEND` to connect
and send once. Any other answer cancels before connecting. After the server
acknowledges the send, write a new note on your phone to test reception.

Omit `--self-chat` to enter an international number and review the recipient.
Use a private terminal. After WhatsApp acknowledges the send, the example
prints the first new private text from that number within two minutes.
If WhatsApp supplies only a hidden identifier, the example cannot match
it to the approved number. The example never replies automatically.

## Text in RoomKit

Use the existing linked device with RoomKit's source and delivery APIs.
This example assumes `kit` is a RoomKit instance and `directory` is the
`Path` to the paired device. Register your room routing and authorization
rules before attaching the source.

```python
from roomkit_providers.whatsapp.personal import (
    WhatsAppDevice,
    WhatsAppPersonalProvider,
    WhatsAppPersonalSourceProvider,
)

device = WhatsAppDevice(directory)
source = WhatsAppPersonalSourceProvider(device, channel_id="wa")
provider = WhatsAppPersonalProvider(source)
kit.register_channel(provider.channel())
await kit.attach_source("wa", source, auto_restart=False)

# When finished, release the connection and device lock.
await kit.detach_source("wa")
```

- The source starts listening only when explicitly started or attached.
  It receives private texts for the linked account, including pending
  deliveries during login. History sync is disabled. Messages entering a
  room can be stored or reach its agents. Restrict senders and tools in the
  host before exposing a personal account to an agent.
- Each text carries a boolean `metadata["is_offline"]` from WhatsApp.
  To ignore pending deliveries, construct the source with `live_only=True`.
  The Rust provider applies this filter before enqueuing messages on every
  connection. The flag describes delivery from the offline queue. It does
  not guarantee freshness or uniqueness. RoomKit still uses the same
  idempotency key for a message delivered again.
- To answer messages missed during a restart or a short disconnection, set
  `offline_grace` to a number of seconds. Private messages from other people
  that waited no longer than that count as live, even with `live_only=True`:
  their `is_offline` is false, and media, buttons and reactions work as usual.
  Older messages, groups and your own notes keep the flag from WhatsApp.
  Compare `metadata["timestamp"]` with the current time to see the delay.
- The source emits `InboundMessage` with the original text, WhatsApp message
  ID, sender, chat and a deduplication key. It skips edits, statuses and
  reactions. Media is off by default. See [private attachments](#private-attachments)
  and [group attachments](#group-attachments).
  Known phone numbers use E.164. With no phone number,
  the full `@lid` stays routable.
- By default the source skips the linked account's own messages.
  `self_chat=True` adds notes sent to yourself from the phone or another
  linked device. Those notes set `metadata["is_from_me"]` to true.
  The sender is your linked number in E.164 even if WhatsApp supplied a
  LID, so a channel response goes back to **Message yourself**. The provider
  checks the originating device and remembers the last 256 outgoing IDs
  for the active session to suppress echoes.
- Pass `groups=True` to the source to receive and send group texts as
  well. RoomKit uses `group_jid` for the group conversation and replies
  there. The participant remains the sender. Group members' private chats
  have separate rooms.
- `provider.channel()` uses the WhatsApp Personal channel type with text,
  typing, reply and web link buttons. The standard `WhatsAppPersonalChannel("wa", provider=provider)`
  also accepts this provider, but advertises additional media types.
  `provider.send(event, to)` accepts `TextContent` and `RichContent`.
  For a direct, host-approved send after the source reaches `CONNECTED`,
  use `await source.send_text(to, body)`. The host controls approvals.
- A successful `ProviderResult` includes the WhatsApp message ID and
  `metadata["status"]`. `acknowledged` confirms server acceptance.
  `acknowledged_partial` means some recipient devices were skipped during
  encryption. Neither proves handset delivery or reading. A missing ACK
  yields `whatsapp_unconfirmed`. The message may still arrive. No failure
  triggers an automatic resend.
- The SDK feeds a bounded, in-memory inbox of 256 texts. Slow consumers
  can lose messages. Overflow ends the source with an error after the
  queue drains. The provider has no durable replay queue.
- Pass the **same** `WhatsAppDevice` instance to the voice backend or
  `load_contacts()` while the text source is connected. One call or
  lookup can borrow that connection at a time. Hanging up keeps text
  active. Call `device.clear_contacts()` when a conversation ends to drop
  its contact snapshot. Stopping the source also ends any borrowed call. Separate
  processes and device instances still respect the exclusive file lock.

## Group texts

### Find a test group

Use a private terminal and a linked test account. Stop other processes
using that device directory before running these two commands separately.
The first prints group names, membership counts when available and full
group addresses. The second prompts for one of those addresses.

```sh
DEVICE="$HOME/Library/Application Support/roomkit assistant/whatsapp-personal"
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_personal.py "$DEVICE" --list-groups
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_personal.py "$DEVICE" --listen --group
```

Ask a consenting participant on another account to send a text, mention
the linked account with WhatsApp's mention picker and reply to a message.
Look for `(mentioned)` and `(quoted reply)`. The listener only displays
events for the selected group. It hides message bodies unless you add
`--show-text` and sends nothing. Press Ctrl+C to stop.

### Read the directory from Python

Use the same `WhatsAppDevice` as the running source. Without an active
source the device opens a single operation. Each query contacts WhatsApp.
Listing groups requests no participant lists. Load details only for the
group the user selects.

```python
groups = await device.list_groups()
selected = next(group for group in groups if group.jid == approved_group_jid)
details = await device.get_group_metadata(selected.jid)
admins = [member.jid for member in details.participants if member.is_admin]
```

`WhatsAppGroup` has `jid`, `name`, `size` and `is_community`. A community
parent is marked separately. Names can change and two groups can have the
same name. The server can omit the name or size. `WhatsAppGroupMetadata`
adds `description`, `is_announcement` (only administrators can post) and
`participants`. Each participant has a `jid`, `is_admin` and `is_super_admin`.
The list can be partial. Keep hidden-number identifiers ending in `@lid`
intact. Keep this directory private, including when preparing a model prompt.

### Receive mentions and send a quoted reply

With `groups=True`, the source receives private texts and texts from all
groups. Filter before sending anything to a model or a room. This example
assumes the host approved a single group on this account and enabled replies.
It sends a fixed acknowledgement on a native mention or a reply to a
recent send. Run it only with a consenting test group.

```python
from roomkit.models import InboundResult
from roomkit_providers.whatsapp.personal import WhatsAppPersonalSourceProvider

source = WhatsAppPersonalSourceProvider(device, "wa", groups=True, live_only=True)

async def receive(message):
    meta = message.metadata
    if (
        meta["is_group"]
        and meta["group_jid"] == approved_group_jid
        and (meta["mentions_self"] or meta["is_reply_to_assistant"])
    ):
        result = await source.reply_text(message, "Thanks for the question.")
        if not result.success:
            print("Reply unconfirmed. Check WhatsApp before retrying.")
    return InboundResult()

await source.start(receive)
```

Group messages add five fields to `metadata`.

| Field | Meaning |
| --- | --- |
| `mentioned_jids` | Distinct user addresses from the outer text's native mentions. |
| `mentions_self` | A mention matches the linked account's phone JID or LID. Typing a display name alone does not count. |
| `quoted_message_id` | Same-group message ID, or `None` without a valid quote. |
| `quoted_sender_jid` | Author of that quote as supplied by the sender, or `None`. |
| `is_reply_to_assistant` | The author matches the linked account and the ID matches a recent acknowledged text sent by this session in this group. |

These are conversation hints. They grant no permissions. The last flag
includes manual sends through this source.

### Receive your own group texts

Turn on `own_group_messages` alongside `groups` to include new group texts
sent from the phone or another linked device. The provider checks the
originating device and sender and filters recent outgoing IDs, including
sends still waiting for acknowledgement. Private self-chat stays separate.

```python
source = WhatsAppPersonalSourceProvider(
    device, "wa", groups=True, live_only=True, own_group_messages=True
)

async def owner_only(message):
    meta = message.metadata
    if (
        meta.get("is_group") is True
        and meta.get("is_from_me") is True
        and meta.get("group_jid") == meta.get("chat_jid") == approved_group_jid
        and message.sender_id == f"+{device.account}"
    ):
        return await kit.process_inbound(message)
    return InboundResult()
```

Apply this check before adding anything to a room's context. The source
still receives other people's messages. Everyone in the group can see
a reply, even when only the owner can trigger it.

### Group typing and reactions

After the host has authorized the account, group and sender, address
typing to the **group JID**. Pause before sending a quoted reply.
The status reports a local write. A successful write does not guarantee
that a particular device displays the indicator.

```python
await source.send_typing(approved_group_jid)
try:
    body = await prepare_answer(message)
finally:
    await source.send_typing(approved_group_jid, is_typing=False)
await source.reply_text(message, body)
```

Use `await source.react_to_group(message, "👍")` for a reaction on the
original group message. An empty emoji removes the account's reaction.
The original group, author and message ID must match a recent text read
on this session. The provider uses the original sender and ownership
information for messages sent by the phone as well as other participants.
This operation needs `groups=True` and works independently of self-chat.

### Private reactions

After authorizing a live incoming private message, call
`await source.react_to_private(message, "👀")` and use the same method with
`""` to remove the reaction. This works with groups and self-chat disabled.
The original chat, sender and message ID must match an event read from
the same session. Offline messages, outgoing copies and button responses
are excluded. The session tracks the last 256 eligible private texts by
routing information only. Attachments use their separate window below.

### Delivery and read receipts

The source leaves incoming messages unread. While the account's phone is
offline, their senders also see no sign of delivery. Set
`delivery_receipts=True` on `WhatsAppPersonalSourceProvider` to report
delivery for every message this device receives, including those the host
ignores or that `live_only` skips.

Once the host has accepted a message, call `await source.mark_read(message)`.
This also clears the unread badge on the account's other devices, so avoid it
on a personal account whose owner still has to see the message. It works in
private chats and groups, for the last 256 messages read in this session.
Your own messages are excluded.

The return value is a local status, as for typing. WhatsApp shows the message
as read only if both accounts allow read receipts. In a group, the sender
sees it once every member has read the message.

### Send a private voice note

With a connected source, authorize the recipient and supply signed 16-bit
little-endian mono PCM. Use 8, 12, 16, 24 or 48 kHz and a maximum duration
of two minutes. The default is 24 kHz. Incoming media permissions are
independent. The destination must be a private number or user JID.

```python
await source.send_recording(recipient)
try:
    pcm = await synthesize_reply()
finally:
    await source.send_recording(recipient, is_recording=False)

if still_authorized(recipient):
    result = await source.send_voice_note(recipient, pcm, sample_rate=24000)
```

The native worker encodes Ogg Opus in memory and uploads the encrypted
media before sending a push-to-talk message with its duration and waveform.
Both operations use the existing linked session. A recording status is a
local transport result. A successful voice note result includes the message
ID acknowledged by WhatsApp. An upload failure (`whatsapp_upload_failed`)
occurs before submitting the message. Avoid automatic retries when delivery
is unconfirmed.

### Private attachments

Set `private_media=True` on `WhatsAppPersonalSourceProvider` to receive live
incoming one-to-one photo and voice note events. This works with groups
disabled. The option covers all private senders, so check your account,
sender and media permissions before passing a caption to an agent or
requesting any bytes. A display name cannot authenticate a sender.

`metadata["private_media"]` is `"photo"` or `"voice"`. The `TextContent`
body is the caption or an empty string. Call
`await source.download_private_media(message)` on the original event after
authorization. The result is a JPEG up to 8 MiB or decoded mono PCM16LE
at 16 kHz from an Ogg Opus voice note up to 4 MiB and two minutes.
Apply image size limits before rendering.

Only the current native session holds the last 256 private attachment
references. It checks the chat, raw sender, message ID and kind. Private
attachments cannot be quoted, reacted to or fetched with group methods.
Self-chat, outgoing copies, offline deliveries, disappearing and view-once
media, ordinary audio files, videos and documents are excluded.

### Group attachments

Set both `groups=True` and `group_media=True` on
`WhatsAppPersonalSourceProvider` to receive live group attachment events.
The content remains `TextContent`. Its body holds the photo caption or an
empty string. The optional `metadata["group_media"]` is `"photo"` for a
JPEG or `"voice"` for a push-to-talk Ogg Opus recording. Native mentions
and same-group replies come from the media's own context.

Check the linked account, group, participant, permissions and trigger
before calling `await source.download_group_media(message)`. The source
uses the original session, chat, sender, message ID and media kind.
Keys and download paths stay in the native session. No attachment bytes
are fetched on delivery. The SDK downloads encrypted content and verifies
its authentication and digests. The result is JPEG bytes (up to 8 MiB)
or decoded mono signed 16-bit little-endian PCM at 16 kHz (up to two
minutes, 4 MiB encoded). Apply image size limits before rendering.

Offline, disappearing and view-once media are excluded. Private media,
audio files, videos and documents are outside this option. A recent
attachment can be quoted or reacted to like a text. The quote includes
the original message ID and a caption or icon, without the file itself.

### Quoted reply limits

The live session keeps the latest 256 acknowledged group send IDs and
the latest 256 eligible group messages read across all groups in memory.
Only texts up to 4,096 characters can be quoted. The provider matches the
chat, original sender and message ID and quotes the original plain text
without nested mentions. Missing, expired or mismatched references fail
without sending a plain text fallback. A new session starts with empty
history. Use `source.send_text(group_jid, body)` for an ordinary group text.

## Route only your notes to an agent

The source still receives ordinary private messages with `self_chat=True`.
For a personal agent, filter them before RoomKit creates a room. Use this
alternative to `kit.attach_source` with the same imports and a `kit` that
already has your agent routing configured.

```python
from roomkit.models import InboundResult

source = WhatsAppPersonalSourceProvider(device, "wa", live_only=True, self_chat=True)
kit.register_channel(WhatsAppPersonalProvider(source).channel())

async def notes_only(message):
    if message.metadata.get("is_from_me") is True and message.metadata.get("is_group") is False:
        return await kit.process_inbound(message)
    return InboundResult()

await source.start(notes_only)  # Runs until another task calls await source.stop().
```

Other linked devices on this account can also write notes. Keep tool
approvals in the host. RoomKit Assistant 0.7.0 ships without this listener.
The development version has its own opt-in listener under **Integrations
→ Communications → Configure WhatsApp → Private messages → Chat with Assistant on WhatsApp**. It uses
the Text chat model and keeps the conversation separate from desktop tools.

## Reply and link buttons

Version 0.1.0a3 adds native reply and web link buttons for direct chats.

For a direct chat, pass a RoomKit `RichContent` to the channel or to
`source.send_rich`. Use the same button fields as Telegram. A button has
`text` and either `callback_data` for a reply or `url` for a web link.

```python
from roomkit.models import RichContent

card = RichContent(
    body="Where should we go?",
    buttons=[
        {"text": "Montréal", "callback_data": "mtl"},
        {"text": "Québec", "callback_data": "qc"},
        {"text": "View map", "url": "https://www.openstreetmap.org/"},
    ],
)
result = await source.send_rich(approved_number, card)
```

For simple choices use `quick_replies=["Montréal", "Québec"]`. Each label
also serves as its callback value. Use one to three buttons in total,
each with a distinct single-line label of up to 20 characters. The body
can contain up to 1024 characters. Reply data is limited to 256 bytes.
Buttons are unavailable in groups.

Links must be absolute HTTP or HTTPS URLs of up to 2048 bytes without
embedded credentials. A link opens on the recipient's device. The provider
does not fetch the URL and receives no callback for an opened link. On a
mixed card only a reply button can consume the pending choice.

The provider stores callbacks in memory and sends an opaque button ID.
The first matching live tap on the latest acknowledged card for a recipient
arrives as text with the saved label, `metadata["callback_data"]` and
`metadata["button_message_id"]`. Verify that the sender and original message
ID still match your pending question. Stopping the source or exceeding 64
pending chats discards old cards. A plain text reply has no button metadata.

To check whether your phone shows buttons in **Message yourself**, quit
Assistant to release the device, run the example and type `SEND` for one
test card. Tap a city within two minutes. An ACK alone cannot verify display.

```sh
uv run --no-project --python 3.12 --with . python ../roomkit-examples/python/messaging/whatsapp/whatsapp_personal.py \
  "$HOME/Library/Application Support/roomkit assistant/whatsapp-personal" \
  --self-chat --buttons
```

## Typing, reactions and polls

On a connected source, pass the same approved number to the typing
indicator and the reply. On accounts migrated to WhatsApp's linked
identifiers (LIDs), the provider uses the known LID for that number, or
the linked device's own LID for Message yourself. It keeps the phone
number when the account still uses phone addressing or no mapping is
known. Typing does not trigger a contact sync. The provider uses the SDK's
[chat state methods](https://github.com/oxidezap/whatsapp-rust-docs/blob/main/api/chatstate.mdx)
without changing global presence. Pause typing **before** sending the
reply, including when generation fails or is cancelled.

```python
try:
    await source.send_typing(to)
    body = await prepare_reply()
finally:
    await source.send_typing(to, is_typing=False)
result = await source.send_text(to, body)
```

For long turns, renew typing every four seconds while the reply is being
prepared. Stop the renewal task before pausing. A return value of `sent`
means the local transport completed the write. Chat states have no
delivery acknowledgement. WhatsApp controls whether the indicator
appears on each device, including in Message yourself. Other status
values include `unavailable`, `stopping`, `send_failed`, `timeout` and
`unconfirmed`. Continue preparing the reply even if the signal fails.

To isolate typing from the assistant, quit any app using this device
directory. Open **Message yourself** on your phone and run the example from
the provider checkout. Watch for the indicator for 12 seconds.

```sh
uv run --no-project --python 3.12 --refresh-package roomkit-providers --with . \
  python ../roomkit-examples/python/messaging/whatsapp/whatsapp_personal.py \
  "$HOME/Library/Application Support/roomkit assistant/whatsapp-personal" \
  --self-chat --typing-test
```

To check with a separate consenting test account, omit `--self-chat` and
enter its number when prompted. Check the display on that account's phone.

- Enter `TYPE` for typing signals only.
- Enter `SEND` to send two real texts to the displayed chat. The test waits
  for WhatsApp to acknowledge `START` before it begins, then sends `END`
  after pausing. An unconfirmed `START` stops the test. Check the receiving
  phone for both texts since a server acknowledgement does not confirm delivery.

The example reports local writes at about 0, 4 and 8 seconds, then pauses
at 12 seconds. The `route` field shows the address type used for typing
(`pn` for phone number or `lid` for linked identifier). The source exposes
this as `last_typing_route` without the identifier itself. Neither mode
sends reactions or automatically retries a text.

In **Message yourself**, both texts can arrive with `route=lid` and no
visible typing indicator. The markers confirm text delivery only. To
compare with the official client, keep the chat open on your phone and
type in the same chat on WhatsApp Web without sending anything.

When `self_chat=True`, two additional operations target the linked account
only. In the verified note callback, pass the current note's
`provider_message_id` to `await source.react_to_self(message_id, "👍")`.
An empty emoji removes the reaction. To request a single-choice poll, use
`await source.send_self_poll("Which drink?", ["Tea", "Coffee"])`. Both
operations return a `ProviderResult` and wait for a matching message ACK.

Keep the acknowledged question ID. The first valid single vote on the
latest question arrives as text containing the exact label, with
`metadata["poll_id"]` pointing to the question. Check it against the
question you are still waiting on. Ignore superseded questions. The
provider keeps the question secret in memory and verifies the voter,
the original question and the option hash. It excludes offline votes.
Stopping the source ends this interaction.

## Integration boundary

- The module `roomkit_providers.whatsapp.personal` in `roomkit-providers` exposes
  `WhatsAppDevice`, `Pairing`, `WhatsAppVoiceBackend`, `WhatsAppVideoBackend`,
  `WhatsAppPersonalSourceProvider` and `WhatsAppPersonalProvider`.
  The PyO3 extension adapts Python arguments, results and exceptions.
  The Rust provider owns the Tokio worker, SDK, SQLite session, call handle
  and bounded PCM and H.264 channels. An exclusive file lock prevents simultaneous use of a device.
- Assistant owns the directory of contacts, selected agent, owner consent and
  reports. Its `telephony_call` tool accepts an optional `service` of
  `whatsapp` or `sip`. The host authorizes the service and destination together.
  WhatsApp calls cannot specify a JID, transfer a call or send keypad tones. There is no
  PSTN route, SIP fallback or automatic redial.
- Call requests go directly to `telephony_call`. When contact search is
  enabled, opening a name search loads a WhatsApp contact snapshot into
  local memory once per conversation. This can connect to WhatsApp before
  approval. Dialing always waits for the owner's choice. Explicit phone
  numbers bypass directory loading. The separate `whatsapp_find_contact`
  tool is for standalone searches. It returns a temporary reference scoped
  to the agent and conversation. The model never receives the list or
  the number selected in the window.
- Each approved call restores the same linked device and verifies its identity
  before opening the socket and again before dialing. If the SDK lacks the
  number-to-LID mapping it asks WhatsApp about that approved number only.
  An ambiguous response stops the call. A sent offer is only dialing. Agent audio starts
  after media connection. A disconnect before pickup without a reliable reason
  is reported as a failure. A ring timeout is reported as no answer. If a send
  or termination is interrupted, the remote outcome can be uncertain.
- After a connected call, the SDK sends one termination to the answering
  device and stops local media. The provider keeps the signaling connection
  open for up to two seconds for a matching WhatsApp reply. It checks the
  destination and call ID on the outgoing termination, then matches the
  acknowledgment by the ID of that specific stanza.
- `hangup_status=acknowledged` confirms the signaling exchange. The remote
  phone's screen cannot be verified. A missing reply (`ack_timeout`), an
  error (`ack_error`) or an unverifiable delivery triggers a warning in
  Assistant. `already_ended` means the call ended before local termination.
  Cancelling a ringing call can target several devices. In that case
  `sent` reports only the SDK's local send result. The provider never
  retries a stale hangup.
- The line implements the outgoing portion of the Python
  `roomkit_tools.roomkit_telephony.RoomKitTelephonyBackend` contract. RoomKit's
  existing realtime adapter bridges the line's PCM callbacks. The separate
  STT/TTS path uses the voice backend directly. PCM is mono 16-bit little-endian
  at 16 kHz. The provider feeds Opus 960 samples every 60 ms.

## Offline checks and updates

From the repository root, run the Rust and installed-package tests. The synthetic
peer, QR and empty SQLite database do not need a WhatsApp login.

```sh
cargo test --locked -p roomkit-providers-whatsapp-personal
cargo clippy --locked --manifest-path bindings/python/Cargo.toml --all-targets -- -D warnings
uv run --no-project --isolated --python 3.12 --with . --with pytest --with pytest-asyncio python -m pytest -q tests/python/whatsapp
```

From the Assistant checkout with its test dependencies installed, run the UI
and telephony integration tests.

```sh
QT_QPA_PLATFORM=offscreen uv run --no-sync \
  --with ../roomkit-providers python -m pytest -q tests/test_phone_whatsapp.py tests/test_send_message.py
```

The [workspace manifest](../../Cargo.toml) selects one SDK revision for
both Rust and Python. Only the provider tests enable the SDK test fixture.
When updating it, regenerate both lockfiles and run the
[RTC compatibility checks](README.md#rtc-dependencies).
