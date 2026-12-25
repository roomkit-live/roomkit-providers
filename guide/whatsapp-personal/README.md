# Calling a WhatsApp contact from RoomKit

The [Rust provider](../../crates/roomkit-providers-whatsapp-personal/README.md) and
[Assistant setup guide](python.md)
cover outgoing one-to-one audio calls. The Rust client, linked device and
audio bridge live in `roomkit-providers`. The destination must be reachable
on WhatsApp. International numbers cannot route calls to the public phone
network through WhatsApp.

This guide records the offline experiment and dependency choices from
14 December 2026. It also outlines the remaining work for a Rust application.

## Run the experiment

From the repository root, with Rust 1.99.1, a C compiler and CMake for Opus,
run the following command.

```sh
cargo test --manifest-path guide/whatsapp-personal/Cargo.toml
```

The [original experiment](Cargo.toml) records the SDK and RoomKit versions
tested on 14 December. The provider itself belongs to the main workspace. The first
build downloads dependencies and creates a local `Cargo.lock`. Subsequent
runs can use `--locked --offline`. The tests need no credentials, QR code,
microphone or real recipient.

In [offline.rs](offline.rs), a RoomKit room uses a scripted model and the
[roomkit-tools adapters](https://github.com/roomkit-live/roomkit-tools/blob/12dfebb7efa81f451e04f7756df70b08a05afefd/adapters/roomkit/src/telephony.rs).
The SDK's [in-memory test server](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/src/test_support/call.rs#L78-L105)
gives the WhatsApp client two synthetic devices and a preloaded mapping
between a phone number and a WhatsApp identifier.

| Test | Expected result |
| --- | --- |
| Call, check, hang up, check again | One audio offer and no video. The model sees `dialing → dialing → cancelled → cancelled`. The client sends termination and removes the call from its registry. |
| Offer send failure | The result stays `unknown`. Replaying the request sends no second offer. A different room cannot read the call. |
| Audio | Three 20 ms RoomKit chunks form a 960-sample frame. The SDK's Opus encoder and decoder return non-silent PCM accepted by RoomKit. |
| Relay startup | A UDP listener on `127.0.0.1` receives the client's first DTLS packet. |

The synthetic peer never answers. The test backend accepts a fixed mission
without starting a voice agent. The SDK's separate [relay test](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/src/voip/transport/native.rs#L3544-L3712)
exchanges bidirectional audio over loopback UDP. It passed on the pinned
revision and on a temporary copy with the four RTC dependencies aligned.
Run it in a checkout of the pinned SDK using its lock file.

```sh
cargo +1.99.1 test --locked -p whatsapp-rust --lib --features voip native_transport_relays_packets_over_loopback_udp
```

## Why pin a commit from main?

The SDK already supported calls in [v0.8.0](https://github.com/oxidezap/whatsapp-rust/tree/v0.8.0).
The [188 commits since that release](https://github.com/oxidezap/whatsapp-rust/compare/v0.8.0...7b0ba6296c61fd781ca1eba48f04b955132fd44c)
include a [DTLS certificate fix](https://github.com/oxidezap/whatsapp-rust/commit/f94f5012904cbf09b5df88d9ebb18cd7ae146c12)
and improvements to [reconnection](https://github.com/oxidezap/whatsapp-rust/pull/2336)
and [microphone signaling](https://github.com/oxidezap/whatsapp-rust/pull/2232).
After a restart the client can also [retrieve an identifier from disk](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/src/voip/direct_client.rs#L95-L117)
when its memory cache is empty.

The results below were obtained on macOS Apple Silicon with Rust 1.99.1,
`roomkit-rs` at `2a58f600` and `roomkit-tools` at `4f0c09cd`.
See the SDK's [macOS support notes](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/agent_docs/support.md).

| SDK | rcgen | Direct RTC dependencies | Result |
| --- | --- | --- | --- |
| Released 0.8.0 | 0.14.12 | 0.21.1 | 3/4, DTLS failed with `Unsupported key_pair` |
| Released 0.8.0 | 0.14.10 | 0.21.1 | 4/4 |
| Unmodified `7b0ba629` | 0.14.12 | 0.21.1 | 4/4, selected for this experiment |
| Temporary copy of `7b0ba629` | 0.14.10 | 0.21.2 | 4/4 in a project that also builds the SQLite and WebRTC providers |

## RTC dependencies

The [Rust provider](../../crates/roomkit-providers-whatsapp-personal) and
[WebRTC](../../crates/roomkit-providers-webrtc) build in the same Cargo
workspace. The [root manifest](../../Cargo.toml) accepts RTC 0.21. Its
lockfile and the Python binding's lockfile select 0.21.4.

The original SDK required exactly 0.21.1 for `rtc-datachannel`, `rtc-dtls`,
`rtc-sctp` and `rtc-shared`. That prevented Cargo from resolving the provider
with newer WebRTC patch versions. [Upstream PR #2406](https://github.com/oxidezap/whatsapp-rust/pull/2406)
keeps the SDK's 0.21.1 minimum and accepts patch updates below 0.22.
The workspace pins an upstream revision after 0.9.0. It includes [PR #2430](https://github.com/oxidezap/whatsapp-rust/pull/2430),
so a direct video relay can preserve portrait and landscape orientation without re-encoding.
The original experiment above remains a record of the earlier SDK.

After updating the SDK, verify the combined build and the Python package.

```sh
cargo test --locked -p roomkit-providers-whatsapp-personal -p roomkit-providers-webrtc -p roomkit-providers-sqlite
uv run --no-project --isolated --python 3.12 --with . --with pytest --with pytest-asyncio python -m pytest -q tests/python/whatsapp
```

## Call lifecycle

1. The provider restores a linked device and waits for `wait_for_session_ready`.
   The build uses `tokio-native`, `tokio-transport`, `ureq-client`, `ring`,
   `sqlite-storage-bundled` and `voip`. Only tests enable `test-support`.
   Pair by QR and protect the SQLite database. A neonize database requires
   a separate pairing for the Rust client.
2. Assistant accepts a name or international number and a goal through
   `telephony_call`. The optional `service` carries an explicit request for
   `sip` or `whatsapp`. Otherwise the owner can choose among the services
   available for each number. One click approves the service and destination.
   Extensions require SIP. An unavailable service stops the call. The model
   never supplies a JID. The host passes the approved request to
   `roomkit-tools`, which scopes requests by `(room_id, caller_id, request_id)`.
   Assistant permits one active call per conversation.
3. The host prepares a voice agent in a separate room. The provider resolves
   the approved number through the SDK's [phone number to LID mapping](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/src/voip/direct_client.rs)
   and starts audio with `client.voip().call(&peer).audio_opus(mic, speaker).start().await`.
   A sent offer means `dialing`. One busy device cannot establish whether
   the contact is busy on all devices.
4. Wait for [media connection](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/src/voip/facade.rs#L4283-L4306)
   before reporting pickup and playing agent speech. Verify audio separately.
   Monitor `wait_ended()` even when the event queue overflows.
5. The host checks ownership on `telephony_get_call_status` and
   `telephony_hangup`. After pickup, local hangup stops media and keeps
   signaling open for up to two seconds. The provider checks the destination,
   call ID and termination message ID. A matching reply produces
   `hangup_status=acknowledged`. Only a check on the remote handset can
   confirm that its call screen closed. A timeout or error triggers a warning.
   Never retry a stale termination or place another call automatically.
6. Assistant reports the outcome and final transcript to the originating
   conversation. A connection without a reply, no answer, rejection,
   cancellation and failure are distinct outcomes. Keypad tones and blind
   transfer remain SIP-only.

The [PCM interface](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/wacore/src/voip_control/ports.rs#L14-L30)
uses signed 16-bit mono samples at 16 kHz. The bridge sends little-endian
PCM to RoomKit and feeds [Opus](https://github.com/oxidezap/whatsapp-rust/blob/7b0ba6296c61fd781ca1eba48f04b955132fd44c/src/voip/facade.rs#L128-L146)
960 samples every 60 ms. Check the first syllable, pauses and interruptions
on a real handset.

## Text and possible Rust extensions

A native Rust application could share an `Arc<Client>` for messaging and
calls on the same account. Implement `roomkit::voice::VoiceBackend` following
the [WebRTC backend](../../crates/roomkit-providers-webrtc/src/lib.rs).
The host would implement [TelephonyBackend](https://github.com/roomkit-live/roomkit-tools/blob/12dfebb7efa81f451e04f7756df70b08a05afefd/crates/roomkit-tools-telephony/src/lib.rs)
and own the contacts, approval, call registry, agent mission and report.

The [text binding](python.md#text-in-roomkit)
preserves the split between the Python [neonize source](https://github.com/roomkit-live/roomkit/blob/1e5dfe1194a4d86854fd40febfc3ab7cd8ac7d4f/src/roomkit/sources/neonize.py)
and [outbound provider](https://github.com/roomkit-live/roomkit/blob/1e5dfe1194a4d86854fd40febfc3ab7cd8ac7d4f/src/roomkit/providers/whatsapp/personal.py).
The Rust core already covers [direct and group routing](https://github.com/roomkit-live/roomkit-rs/blob/94387b80aa5d3118400e2b6ce460ac549dc89955/crates/roomkit/tests/routing.rs#L1181-L1210)
for `WHATSAPP_PERSONAL`. A native Rust port would need a `WhatsAppProvider` trait,
a [TransportProvider](https://github.com/roomkit-live/roomkit-rs/blob/94387b80aa5d3118400e2b6ce460ac549dc89955/crates/roomkit/src/transport/provider.rs)
constructor, a channel factory and a `SourceProvider` using `EmitCallback::emit`.
Preserve message IDs, filter echoes, keep `@lid` for unknown numbers and
use `group_jid` for group replies. Replay the Python text, media, voice
note and reaction cases. Keep neonize available while validating the port.

## At the next upstream release

- Verify the DTLS fix, call APIs and RTC versions. Switch the workspace dependency
  to the upstream release, update the source policy in `deny.toml` and
  regenerate the workspace and Python lockfiles.
- Run the provider tests, these four tests, the upstream UDP relay test and
  a combined build with WebRTC and SQLite.
- Use a dedicated account and a consenting recipient. Verify a question and
  answer in the original room, then cover rejection, no answer, interruption,
  network loss and hangup from each side. Keep identifiers, QR codes, keys
  and audio out of logs.

The [upstream project](https://github.com/oxidezap/whatsapp-rust#disclaimer)
warns that using this unofficial client can lead to account suspension.
