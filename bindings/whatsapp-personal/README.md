# WhatsApp Personal voice for RoomKit

This experimental provider makes individual outgoing WhatsApp audio calls.
It requires Python 3.12+, Rust 1.95+, a C compiler and CMake. The local build
was tested on macOS arm64 with Python 3.12 and Rust 1.99.1.

[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust#disclaimer) is an
unofficial linked-device client. WhatsApp may suspend the account. Use a
dedicated test account and get the recipient's consent. Audio and transcripts
follow the voice model settings in Assistant.

## Try it in RoomKit Assistant

Check out `roomkit-assistant`, `roomkit-tools` and `roomkit-providers` side
by side and set up the Assistant development environment. Use the
`roomkit-tools` checkout for its telephony adapters. The published 0.4.0
package lacks those adapters. Run this from the Assistant checkout.

```sh
uv run --no-sync --with ../roomkit-tools \
  --with ../roomkit-providers/bindings/whatsapp-personal python -m roomkit_assistant
```

The first run builds the extension. The extra package is scoped to this
command. Use the same command on subsequent launches. The SIP extra is
optional. The standard Assistant distribution does not bundle this module.

To also use SIP in the same conversation with the local RoomKit checkout,
launch from the Assistant directory with both sets of dependencies.

```sh
PYTHONPATH=../roomkit/src uv run --no-sync --with ../roomkit-tools \
  --with ../roomkit-providers/bindings/whatsapp-personal \
  --with 'aiosipua[rtp]>=0.7.1' --with 'aiortp[g722]>=0.8.0' \
  python -m roomkit_assistant
```

1. Configure a working voice in Conversation. Open **Settings → Integrations
   → Tools → Phone**, enable **Allow phone calls** and open **WhatsApp
   Personal** under **Configure service**. This menu only chooses the pane to
   edit. **Allow WhatsApp calls** and **Allow SIP calls** can both be on.
   Enable **Call**, **Call status** and **Hang up**. Enable
   **Search WhatsApp contacts** to automatically look up names on the
   linked account when you open a contact search or request a call by name.
2. Click **Link with QR code…**. On the test phone, open **WhatsApp → Linked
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

## Integration boundary

- The Python package `roomkit_providers_whatsapp_personal` exposes
  `WhatsAppDevice`, `Pairing` and `WhatsAppVoiceBackend`. The PyO3 extension
  owns the Tokio worker, SDK, SQLite session, call handle and bounded PCM
  channels. An exclusive file lock prevents simultaneous use of a device.
- Assistant owns the directory of contacts, selected agent, owner consent and
  reports. Its `telephony_call` tool accepts an optional `service` of
  `whatsapp` or `sip`. The host authorizes the service and destination together.
  WhatsApp calls cannot specify a JID, transfer a call or send keypad tones. There is no
  inbound handler, PSTN route, SIP fallback or automatic redial.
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

From this directory, run the Rust and installed-package tests. The synthetic
peer, QR and empty SQLite database do not need a WhatsApp login.

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
uv run --no-project --isolated --python 3.12 --with . --with pytest --with pytest-asyncio python -m pytest -q tests
```

From the Assistant checkout with its test dependencies installed, run the UI
and telephony integration tests.

```sh
QT_QPA_PLATFORM=offscreen uv run --no-sync --with ../roomkit-tools \
  --with ../roomkit-providers/bindings/whatsapp-personal python -m pytest -q tests/test_phone_whatsapp.py
```

The production and test dependency entries in [Cargo.toml](Cargo.toml) pin
[main at 7b0ba629](https://github.com/oxidezap/whatsapp-rust/tree/7b0ba6296c61fd781ca1eba48f04b955132fd44c).
Only tests enable the upstream test fixture. A separate Cargo workspace avoids
the incompatible RTC pins in the main WebRTC provider. On the next upstream
release, check the [compatibility notes](../../guide/whatsapp-personal/README.md),
update both dependency entries and the separate experiment, regenerate the lock
and repeat the tests before trying a live call.
