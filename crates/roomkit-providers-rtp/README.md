# RoomKit audio and video over RTP

RTP carries the media. You can use it without SIP. Choose the backend based
on who sets up the call.

| What your application knows | Backend | Cargo feature |
| --- | --- | --- |
| A gateway already supplied the destination IP, UDP port and codec | `RtpVoiceBackend` | None |
| Your gateway supplies audio and H.264 destinations | `RtpVideoBackend` | None |
| Your application needs to dial a number, accept a call or register with a PBX | `sip::SipVoiceBackend` | `sip` |
| An incoming SIP call may carry audio and video | `sip::SipVideoBackend` | `sip` |

The backends share the same RTP engine. Only the optional SIP module depends on
`aiosipua` and handles SIP Digest authentication. Audio and video are unencrypted.
Use a protected network for private calls.

## Standalone RTP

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
The adjacent port carries RTCP. With local port zero the OS selects an RTP
port and the backend reserves the next port for RTCP. The remote endpoint must send from its configured
ports. Use trusted signaling to choose that endpoint.

RoomKit receives and sends signed mono PCM16 in little-endian order. The wire
formats are PCMU (payload type 0, the default), PCMA (8), G.722 (9) and
L16 (11). Match the clock rate to the negotiated media, 8 kHz by default.
For G.722, use `payload_type: 9` and keep `clock_rate: 8000`. Each 20 ms
packet carries 320 PCM samples at 16 kHz in 160 bytes, advancing the RTP
timestamp by 160 ticks as specified in [RFC 3551 §4.5.2](https://www.rfc-editor.org/rfc/rfc3551.html#section-4.5.2).
Streaming playback
joins partial samples and pads the last packet to 20 ms. Telephone events use
payload type 101 and RTCP reports average five seconds apart by default.

The standalone backends take no credentials. They use plain RTP and
do not support SRTP. Treat the addresses and session metadata
provided by the application as private.

### Standalone video

`RtpVideoBackend` adds an H.264 track to each audio call. The video
destination can also come from `video_remote_addr` in session metadata.
Both socket pairs must open before the call becomes visible. Disconnecting
either side ends the entire call.

```rust
use roomkit::{video::AudioVideoBackend, voice::VoiceBackend};
use roomkit_providers_rtp::{RtpVideoBackend, RtpVideoBackendOptions, RtpVoiceBackendOptions};

# async fn run() -> Result<(), roomkit::ChannelError> {
let backend = RtpVideoBackend::new(RtpVideoBackendOptions {
    voice: RtpVoiceBackendOptions {
        local_addr: ("127.0.0.1".into(), 40200),
        remote_addr: Some(("127.0.0.1".into(), 40400)),
        ..Default::default()
    },
    video_local_addr: ("127.0.0.1".into(), 40202),
    video_remote_addr: Some(("127.0.0.1".into(), 40402)),
    ..Default::default()
});
let video = backend.video();
video.on_video_received(std::sync::Arc::new(|track, frame| {
    println!("{} received {} bytes", track.id, frame.data.len());
}));
let call = backend.connect(
    &"room".try_into()?, &"caller".try_into()?, &"av".try_into()?, None,
).await?;
let track = video.for_call(&call)?.ok_or("missing video")?;
video.disconnect(&track).await?;
# Ok(())
# }
```

Payload type 96 and a 90 kHz clock are the defaults. The video output
accepts a raw NAL unit or one Annex B access unit per chunk. Only its last
packet carries the marker bit. Incoming frames contain individual NAL units
without start codes. Use separate port allocators for concurrent calls or
let the OS choose the ports. The track metadata includes `video_local_addr`.

## SIP calls

Enable the `sip` feature to set up calls over UDP. SIP establishes and ends
the call. The SDP offer and answer describe the media addresses and codecs.
Media then travels over RTP.

### Receiving SIP video

Use `SipVideoBackend` for incoming offers with optional video. Configure
authentication, trusted peers and media relay addresses on `voice` as for
the audio backend. Each accepted video call uses two RTP/RTCP pairs from
the same port range. Leave at least four consecutive ports starting at an
even port. A call that needs a second pair when none is available receives
503. A peer offering only unsupported video codecs can still use audio.

```rust
# #[cfg(feature = "sip")]
# async fn listen() -> Result<(), roomkit::ChannelError> {
use roomkit::{video::AudioVideoBackend, voice::VoiceBackend};
use roomkit_providers_rtp::sip::{SipVideoBackend, SipVideoBackendOptions, SipVoiceBackendOptions};
use std::sync::Arc;

let phone = SipVideoBackend::new(SipVideoBackendOptions {
    voice: SipVoiceBackendOptions {
        local_sip_addr: ([127, 0, 0, 1], 0).into(),
        ..Default::default()
    },
    ..Default::default()
});
let tracks = phone.video();
let unsubscribe = phone.on_call(Arc::new(move |call| {
    if let Some(track) = tracks.get_session(&call.id) {
        println!("Negotiated video codec {}", track.metadata["video_codec"]);
    }
}));
let address = phone.start().await?;
// Keep the listener alive while serving calls at this address.
# let _ = address;
unsubscribe();
phone.close().await?;
# Ok(())
# }
```

H.264 is enabled by default. Add `"VP8"` or `"VP9"` to
`supported_video_codecs` to receive complete encoded frames in those formats.
The transport does no transcoding. The video track is available to
`on_call` before the voice and video ready notifications. The two tracks
retain the original SIP session ID when admitted to a room.

An in-dialog INVITE can move the media to another approved address.
Both destinations are validated before either changes. A rejected update
leaves the call running. As in Python, `dial` originates audio calls.

### Call admission and audio settings

Set `SipVoiceBackendOptions.audio` to a `SipAudioOptions` value to change
jitter capacity, prefetch, gap handling, packet loss concealment, comfort
noise, adaptive playout or duplicate transmission. By default the receiver
uses 32 packets, no prefetch, gap skipping and concealment. Timed playout,
comfort noise emission and redundancy are opt-in. Set `user_agent` for the
SIP response header or `server_name` for the SDP session name.

Use `set_auth_resolver` or `set_async_auth_resolver` for dynamic credentials.
Returning no password permits the static lookup. A lookup error rejects the
request. The invite filter runs after authentication, before either media
pair is reserved. The filter sees the source address and serialized request
with Authorization and Proxy-Authorization removed.

```rust
# #[cfg(feature = "sip")]
# fn configure(phone: &roomkit_providers_rtp::sip::SipVideoBackend) {
use std::sync::Arc;

phone.set_invite_filter(Some(Arc::new(|peer, _request| {
    Box::pin(async move {
        Ok((!peer.ip().is_loopback()).then(|| (403, "Local calls only".to_owned())))
    })
})));
# }
```

Return `Ok(None)` to accept. A refusal carries a 4xx or 5xx status.
A failed decision or timeout yields 500. Retransmissions share the check.
CANCEL ends the pending invitation even if the hook has not returned.

For either combined backend, subscribe to `VoiceBackend::on_client_disconnected`
for local and remote call endings, including audio-only calls. The SIP
`on_call_disconnected` convenience hook observes remote loss. Use
`disconnect_with_reason` to include an RFC 3326 Reason on an outgoing BYE.
For standalone RTP, `connect_with_ports` accepts application-managed leases
for the audio and video socket pairs. Release them after disconnect.

### Direct call on one machine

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
otherwise the SIP call ID. Only trust these headers from authorized
peers. Duplicate live session IDs are rejected. The audio path supports
PCMU and PCMA at 8 kHz, G.722 at 16 kHz and negotiated telephone events.
To call a wideband extension, set `DialOptions { codec: 9, ..Default::default() }`.
The outgoing default is PCMU. Incoming calls allow all three by default.
If you restrict `supported_codecs`, include the payloads you use for dialing.
The session's `input_sample_rate`, `output_sample_rate` and `codec_sample_rate`
describe the PCM rate. Both G.711 and G.722 negotiate keypad events at 8 kHz.
Set
`rtp_establishment_timeout` or `rtp_inactivity_timeout` to zero to disable
the corresponding check. A remote hangup or a media timeout triggers
`on_call_disconnected` once.

### Connecting to a PBX

By default the Rust phone listens on `127.0.0.1:5060`. For a network PBX,
bind the listener to a reachable interface. Here the PBX uses one address for
SIP and a separate relay for audio. Replace the example addresses with yours.

```rust
# #[cfg(feature = "sip")]
# fn configure() {
use roomkit_providers_rtp::sip::{SipVoiceBackend, SipVoiceBackendOptions};

let pbx = ([192, 0, 2, 12], 5060).into();
let phone = SipVoiceBackend::new(SipVoiceBackendOptions {
    local_sip_addr: ([192, 0, 2, 10], 5060).into(),
    trusted_peers: Some(vec![pbx]),
    trusted_media_ips: Some(vec![[192, 0, 2, 20].into()]),
    ..Default::default()
});
# }
```

- `trusted_peers` matches the IP **and** UDP port of SIP peers, including
  outbound proxies and registrars. Unlisted datagrams receive no reply.
  `None` adds no peer filter. `Some(vec![])` blocks all peers.
- By default Rust accepts an RTP destination in SDP only on the signaling
  peer's IP. Use `trusted_media_ips` to permit additional relay IPs.
  Listing a relay does not let it initiate a SIP call.
- With a wildcard listener, the phone chooses the local address for each
  peer using the routing table. RTP follows that route unless you set
  `local_rtp_ip`. A wildcard listener without a peer list can receive calls
  on every bound interface.

Set `SipVoiceBackendOptions.advertised_ip` when a SIP proxy needs a
different address in Via, Contact and the SDP offer or answer. Use a
unicast IP of the same family as the bound address. The provider still
uses the actual SIP and RTP ports and the original local sockets. This
option does not admit other peers or forward traffic through a router.

### SIP authentication and registration

Digest authenticates SIP requests. Address filters limit where calls can
come from and where audio can go. Neither authenticates individual RTP
packets or encrypts signaling.

For incoming calls, set `auth_users` or install a lookup with
`set_auth_resolver` before starting the phone. A lookup returning `None`
falls back to the static table. Without either, the phone accepts calls
without a challenge. For outbound calls, supply `DialOptions.auth` with
`SipDigestAuth::new(username, password)` to answer a 401 or 407 challenge.

To receive calls through a PBX, call
`desk.register(pbx, username, password, RegisterOptions::default()).await?`
after `desk.start()`. The phone maintains one registration, requesting
300 seconds by default and renewing at 80% of the granted lifetime.
Call `desk.close().await?` to hang up and request removal of the contact.
Obtain credentials from the application's secret store.

### Refreshing and transferring a call

The backend answers a peer's re-INVITE on an established call in either
direction. It keeps the same voice session and local ports. A new RTP
destination must pass the same peer and relay checks as the initial call.
A hold address keeps the previous destination. The backend also handles
a refresh without an SDP offer, including a new destination in the ACK.
It does not switch codecs mid-call.

To transfer an outgoing call, authorize the target URI in your application
and call `blind_transfer` once on that leg. A 202 response to REFER only
means the PBX accepted the request. A final NOTIFY reports the outcome.
The original call stays under application control until either side hangs up.

```rust
# #[cfg(feature = "sip")]
# async fn forward(
#     phone: &roomkit_providers_rtp::sip::SipVoiceBackend,
#     call: &roomkit::voice::VoiceSession,
# ) -> Result<(), roomkit::ChannelError> {
use roomkit::voice::VoiceBackend;
use roomkit_providers_rtp::sip::TransferOptions;

let target = "sip:desk@pbx.example.org";
match phone.blind_transfer(call, target, TransferOptions::default()).await? {
    Some(200..=299) => phone.disconnect(call).await?,
    Some(status) => eprintln!("Transfer failed with SIP status {status}"),
    None => eprintln!("Transfer outcome unknown"),
}
# Ok(())
# }
```

The default timeout is 30 seconds. If the dialog ends or the deadline
elapses before a final NOTIFY, the result is `None`. This includes a peer refusing REFER without sending a
notification. Avoid automatically repeating the request on another leg.

### Realtime voice

Enable `sip` and add `roomkit-realtime` at the same revision as `roomkit`.
Wrap a shared phone in `SipRealtimeTransport`. For each call, give the
channel the original session from `on_call` or `dial`. The channel uses
the negotiated PCM rate (8 kHz for G.711 and 16 kHz for G.722) to convert
between the phone and the rates your model needs.

```rust
# #[cfg(feature = "sip")]
# async fn attach(
#     phone: std::sync::Arc<roomkit_providers_rtp::sip::SipVoiceBackend>,
#     call: std::sync::Arc<roomkit::voice::VoiceSession>,
#     provider: std::sync::Arc<dyn roomkit_realtime::RealtimeVoiceProvider>,
# ) -> Result<(), roomkit::ChannelError> {
use roomkit::voice::VoiceBackend;
use roomkit_providers_rtp::sip::SipRealtimeTransport;
use roomkit_realtime::{RealtimeVoiceChannel, RealtimeVoiceChannelOptions};
use std::sync::Arc;

let transport = Arc::new(SipRealtimeTransport::new(Arc::clone(&phone)));
let channel = RealtimeVoiceChannel::new(
    "realtime".try_into()?, provider, transport,
    RealtimeVoiceChannelOptions {
        input_sample_rate: 16000,
        output_sample_rate: 24000,
        ..Default::default()
    },
)?;
let session = channel.start_session(
    "room".try_into()?, "caller".try_into()?, Arc::clone(&call), Default::default(),
).await?;

// Keep the channel alive for the conversation. At local teardown:
channel.end_session(&session).await;
phone.disconnect(&call).await?;
# channel.close().await;
# Ok(())
# }
```

A remote hangup ends the bound realtime session. Closing the adapter
detaches its sessions and subscriptions and leaves the phone running.
To end the call locally, disconnect the original SIP session as shown above.

The adapter combines model chunks into 20 ms packets. At the end of a
response it pads a short final packet with silence. Playback observers see
the emitted PCM, the number of unpadded bytes in `played_bytes` and a final
`playback_ended` marker. `wait_playback` waits through the last packet's
estimated duration. An interruption discards queued samples. The phone's
actual speaker timing is unknown.

The voice session metadata includes `packets_lost` for confirmed gaps
and `concealed_frames` for synthesized replacements. The counters start at
zero, are cumulative per call and remain available at disconnect. A sender
pause alone does not imply a missing RTP sequence number.

### Interoperability tests

To exercise the Rust and Python backends together, use an interpreter with
this checkout's Python package, the SIP extra, pytest and pytest-asyncio.
Install `aiortp` for the independent Python video peer. Both Python
backends include G.722. The test exchanges audio and keypad
events with both Python backends in both directions without a PBX. It
also sends a fragmented H.264 picture from Python to Rust and back over
standalone RTP and a SIP call.

```sh
ROOMKIT_PYTHON=/path/to/python cargo test -p roomkit-providers-rtp --features sip --test python_interop
```

The optional PBX tests use Asterisk with PJSIP on Ubuntu x86-64. The fixture
starts its own instance on loopback in a temporary directory, generates
one-time credentials and removes the configuration on exit. It checks
authenticated echo for all three codecs, a realtime channel with a simulated
model at 16 kHz input and 24 kHz output, a call to a registered extension,
a blind transfer to a third extension, two-way audio after the original
caller leaves, hangup and contact removal. It runs with a single PBX address
and with separate signaling and media addresses. The Rust test also checks
that an unlisted relay is rejected. Run from the workspace root.
Pass the executable path printed by Cargo as `SIP_PBX_TEST`. To use unpacked
Ubuntu packages, set `ASTERISK_ROOT` to the directory containing `usr/`.

```sh
cargo test --locked -p roomkit-providers-rtp --features sip --test sip_pbx --no-run
bash scripts/no-network.sh python3 crates/roomkit-providers-rtp/tests/asterisk.py "$SIP_PBX_TEST"
```

To check the installed Python SIP backend against the same PBX, use the
interpreter with the SIP extra installed. This also runs with separate
addresses for signaling and media. The three phones have disjoint local
RTP port ranges. Each test waits for audio from the caller and checks
that Asterisk removed the registered contact on shutdown.

```sh
bash scripts/no-network.sh python -I crates/roomkit-providers-rtp/tests/asterisk.py --python
```
