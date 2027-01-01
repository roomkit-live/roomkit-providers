# RoomKit voice over RTP and SIP

Use `RtpVoiceBackend` when a gateway or application already knows the peer's
RTP address. Each participant gets an independent UDP socket pair, media clock,
jitter buffer and telephone-event receiver. The application supplies the
signaling. The provider calls the Rust `aiortp` library in process.

```rust
use roomkit::voice::{SendDtmfOptions, VoiceBackend};
use roomkit_providers_rtp::{RtpVoiceBackend, RtpVoiceBackendOptions};

# async fn run() -> Result<(), roomkit::ChannelError> {
let backend = RtpVoiceBackend::new(RtpVoiceBackendOptions {
    local_addr: ("127.0.0.1".into(), 40000),
    remote_addr: Some(("127.0.0.1".into(), 40002)),
    payload_type: 8,
    ..Default::default()
});
let call = backend.connect(
    &"room".try_into()?, &"caller".try_into()?, &"voice".try_into()?, None,
).await?;
backend.send_dtmf(&call, '1', SendDtmfOptions::default())?;
backend.disconnect(&call).await?;
# Ok(())
# }
```

Use `remote_addr` in session metadata as a JSON array such as
`["127.0.0.1", 40002]` to override the default peer. Provide a local port
for a single session or a `PortAllocator` for a range of even RTP ports.
The adjacent port carries RTCP. With local port zero the OS chooses the
two ports independently. The remote endpoint must send from its configured
ports. Use trusted signaling to choose that endpoint.

RoomKit receives and sends signed mono PCM16 in little-endian order. The wire
formats are PCMU (payload type 0, the default), PCMA (8) and L16 (11). Match
the clock rate to the negotiated media, 8 kHz by default. Streaming playback
joins partial samples and pads the last packet to 20 ms. Telephone events use
payload type 101 and RTCP reports average five seconds apart by default.

This is plain RTP. Use an appropriate protected network for private media.
Standalone RTP does not negotiate SIP, SRTP, video or optional Python codecs.
The backend does not take credentials or log media. Treat addresses and
application-supplied session metadata as private.

## Local SIP calls

Enable the `sip` feature for `roomkit_providers_rtp::sip::SipVoiceBackend`.
It uses `aiosipua` for signaling and the same bound `aiortp` sockets for the
entire call. It supports direct calls and calls through a PBX on the same
loopback address. Use trusted local peers. SIP signaling uses UDP and the
media is plain RTP. Digest authenticates requests but leaves signaling and
audio unencrypted. For a remote PBX, transfer or video, use the Python SIP
provider.

```rust
# #[cfg(feature = "sip")]
# async fn run() -> Result<(), roomkit::ChannelError> {
use roomkit::voice::VoiceBackend;
use roomkit_providers_rtp::sip::{DialOptions, SipVoiceBackend, SipVoiceBackendOptions};

let phone = || SipVoiceBackend::new(SipVoiceBackendOptions {
    local_sip_addr: ([127, 0, 0, 1], 0).into(),
    ..Default::default()
});
let caller = phone();
let desk = phone();
let destination = desk.start().await?;
caller.start().await?;
let call = caller.dial(
    "sip:desk@127.0.0.1", "sip:caller@127.0.0.1", destination,
    DialOptions { codec: 8, ..Default::default() },
).await?;
caller.disconnect(&call).await?;
caller.close().await?;
desk.close().await?;
# Ok(())
# }
```

Use `on_call` to route the original session before `on_session_ready`.
The incoming session uses `X-Session-ID` and `X-Room-ID` when supplied,
otherwise the SIP call ID. Only trust these headers from authorized local
peers. Duplicate live session IDs are rejected. The audio path supports
PCMU and PCMA at 8 kHz and negotiated telephone events. Set
`rtp_establishment_timeout` or `rtp_inactivity_timeout` to zero to disable
the corresponding check. A remote hangup or a media timeout triggers
`on_call_disconnected` once.

Set `SipVoiceBackendOptions.advertised_ip` when a local SIP proxy needs a
different address in Via, Contact and the SDP offer or answer. Use a
unicast IP of the same family as the bound address. The provider still
uses the actual SIP and RTP ports and the original local sockets. This
option does not admit other peers or forward traffic through a router.

### Authentication and registration

For incoming calls, set `auth_users` or install a lookup with
`set_auth_resolver` before starting the phone. A lookup returning `None`
falls back to the static table. Without either, the phone accepts calls
without a challenge. For outbound calls, supply `DialOptions.auth` with
`SipDigestAuth::new(username, password)` to answer a 401 or 407 challenge.

To receive calls through a local PBX, call
`desk.register(pbx, username, password, RegisterOptions::default()).await?`
after `desk.start()`. The phone maintains one registration, requesting
300 seconds by default and renewing at 80% of the granted lifetime.
Call `desk.close().await?` to hang up and request removal of the contact.
Obtain credentials from the application's secret store.

### Interoperability tests

To exercise the Rust and Python backends together, use an interpreter with
this checkout's Python package, the SIP extra, pytest and pytest-asyncio.
Follow the [Python setup for PCMA](../../guide/python.md#check-python-calls-against-rust)
to get the A-law fix missing from the published `aiortp` 0.8.0 wheel.
The test exchanges audio and keypad events in both directions without a PBX.

```sh
ROOMKIT_PYTHON=/path/to/python cargo test -p roomkit-providers-rtp --features sip --test python_interop
```

The optional PBX tests use Asterisk with PJSIP on Ubuntu x86-64. The fixture
starts its own instance on loopback in a temporary directory, generates
one-time credentials and removes the configuration on exit. It checks
authenticated echo for both codecs, a call to a registered extension,
two-way audio, hangup and contact removal. Run from the workspace root.
Pass the executable path printed by Cargo as `SIP_PBX_TEST`. To use unpacked
Ubuntu packages, set `ASTERISK_ROOT` to the directory containing `usr/`.

```sh
cargo test --locked -p roomkit-providers-rtp --features sip --test sip_pbx --no-run
bash scripts/no-network.sh python3 crates/roomkit-providers-rtp/tests/asterisk.py "$SIP_PBX_TEST"
```

To check the installed Python SIP backend against the same PBX, use the
interpreter with the SIP extra installed. This also runs with separate
addresses for signaling and media. The two phones have disjoint local
RTP port ranges. Each test waits for audio from the caller and checks
that Asterisk removed the registered contact on shutdown.

```sh
bash scripts/no-network.sh python -I crates/roomkit-providers-rtp/tests/asterisk.py --python
```
