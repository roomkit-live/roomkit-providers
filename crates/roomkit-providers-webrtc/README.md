# RoomKit WebRTC voice and video

A browser participant exchanges Opus on one bidirectional audio track with a Rust RoomKit service, and optionally VP8 or H.264 [video](#video) from a camera and a [shared screen](#screen-sharing). `WebRtcVoiceBackend` implements `roomkit::voice::VoiceBackend` for both `RealtimeVoiceChannel` and the STT/TTS `VoiceChannel`. An optional ordered data channel (the example names it `text`) receives RoomKit JSON notifications and transcripts.

## Connect a participant

1. The browser adds its microphone track and optionally opens a data channel, creates an SDP offer, and sends it to the application.
2. The application authenticates the request, authorizes the participant for the room, and enforces its call limit before calling `WebRtcConnection::answer(offer_sdp, config).await`. Send the returned SDP to the browser as its answer. The answer contains the server's gathered ICE candidates.
3. Pass the returned `Arc<WebRtcConnection>` to the realtime channel's `start_session`. For cascaded voice, bind the shared `VoiceSession` to the voice channel and call `backend.attach(session, peer)`. Start the session concurrently with returning the answer so the peer can connect while the model starts.
4. For trickle ICE, resolve each client candidate to the same authenticated participant and call `peer.add_ice_candidate(candidate).await`. The host chooses the signaling routes. The GPT-Live example serves `POST /webrtc/offer` for offers, candidates and hangup.
5. When `peer.closed().await` returns, end the RoomKit session. An application can also hang up using `peer.close().await`.

The backend registers 48 kHz mono PCM16 input and output on the session. The realtime channel resamples for its model. Streamed synthesis supplies its own PCM16 sample rate. Outbound audio is paced in 20 ms frames, with up to 240 ms of queued PCM. Interruptions discard queued audio, and a response end pads its last frame. Audio already sent to the browser may still be in its jitter buffer.

## Video

Video is off by default, and an offer with an active video section is refused. List the codecs to accept in order of preference:

```rust
let config = WebRtcConfig {
    video_codecs: vec![VideoCodec::Vp8, VideoCodec::H264],
    ..Default::default()
};
let (peer, answer) = WebRtcConnection::answer(offer, config).await?;
backend.attach(Arc::clone(&call), peer)?;
```

`WebRtcVoiceBackend` implements `AudioVideoBackend`. Pass it to an `AudioVideoChannel`, attach the peer, then join the room with the same `VoiceSession` in `JoinOptions::session`. The video session shares the call's identifier, and hanging up either side ends both. A call that offers no video stays an audio call. `WebRtcConnection::video_codec` returns the negotiated codec.

- **Encoded frames.** The transport does not decode or encode video. Inbound frames are complete `vp8` or `h264` pictures. Add a decoder such as [`FfmpegVideoDecoder`](../roomkit-providers-ffmpeg/README.md) to the video pipeline for vision, filters or recording. Outbound frames must use the negotiated codec, others are dropped with a warning. Accept H.264 only when frames come from an H.264 encoder, for instance for an avatar.
- **Direction.** A participant can send and receive, only send (`sendonly`) or only watch (`recvonly`).
- **Recovery.** Lost packets are retransmitted. After an unrecoverable loss, frames resume at the next keyframe, requested at once. The transport also requests a keyframe every five seconds, so a consumer that starts late soon has a picture. Keyframe requests from a browser reach the call that supplies its video.
- **Limits.** Each participant has one outbound track per video section, so the engine's video bridge suits two participants. Use [LiveKit](../roomkit-providers-livekit/README.md) for larger conferences. Simulcast offers are refused, and renegotiation is not supported.

### Screen sharing

A screen share is a second video section beside the camera. The browser reserves it in its first offer, then starts and stops sharing without a new negotiation:

```js
pc.addTrack(camera, stream);
const screen = pc.addTransceiver('video', { direction: 'sendrecv' });
// After the call is set up:
const [track] = (await navigator.mediaDevices.getDisplayMedia({ video: true })).getVideoTracks();
await screen.sender.replaceTrack(track);
await screen.sender.replaceTrack(null); // stop sharing
```

The first video section is always the camera. For a screen without a camera, set the direction of the first one to `inactive`.

Set `screen_share: true` beside `video_codecs` in `WebRtcConfig`. Without it, an offer with a second video section is refused. Screens have their own `VideoBackend`, for a separate `VideoChannel`:

```rust
let screens = VideoChannel::new("screen".parse()?, backend.screens(), options)?;
// After backend.attach(call, peer):
if let Some(session) = backend.screen_session(&call) {
    // Join the room on the "screen" channel with this session in VideoJoinOptions::session.
}
```

The screen session lasts as long as the call, and leaving it keeps the call. Frames arrive while the participant shares. WebRTC does not signal the start and stop of a share, so announce them through your own signaling or the data channel. The remote track of the second section shows the other participant's screen.

### Bitrate adaptation

The transport estimates what the path to each participant can carry from the delay and loss of the packets it sends, and spreads large pictures over time so that audio is not held up.

- **Video from another call.** When a channel relays a participant's camera or screen, the transport limits the bitrate of the browser that produces it to what its slowest viewer can receive. This needs no setup. The limit lifts as the path recovers.
- **Video from your service.** Follow `WebRtcConnection::available_bitrate()` and keep your encoder below it. The value covers audio and video.

Resolution and frame rate stay the browser's choice. For readable text, set `track.contentHint = 'detail'` on the shared track.

## Deployment

Provide `WebRtcConfig` for each offer. Set its UDP bind address for the media network and supply STUN/TURN servers through `ice_servers`, including short-lived TURN credentials when needed. Set `relay_only` to require relayed candidates. The browser also needs its own ICE configuration and microphone permission on HTTPS or localhost. Authenticate offers and candidates at the host and keep raw SDP, candidates and TURN credentials out of logs. The configuration's debug output omits ICE servers.

For a local call, run `cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-mock`, open the displayed URL, select **WebRTC** and start the conversation. The example uses a loopback-only endpoint and echoes the microphone through the existing mock model.

The transport uses [webrtc-rs](https://github.com/webrtc-rs/webrtc) and [libopus](https://opus-codec.org/). Distributions that include the native codec must include its [license notice](LICENSE-OPUS).
