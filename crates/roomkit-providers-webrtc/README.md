# RoomKit WebRTC voice

A browser participant exchanges Opus on one bidirectional audio track with a Rust RoomKit service. `WebRtcVoiceBackend` implements `roomkit::voice::VoiceBackend` for both `RealtimeVoiceChannel` and the STT/TTS `VoiceChannel`. An optional ordered data channel (the example names it `text`) receives RoomKit JSON notifications and transcripts.

## Connect a participant

1. The browser adds its microphone track and optionally opens a data channel, creates an SDP offer, and sends it to the application.
2. The application authenticates the request, authorizes the participant for the room, and enforces its call limit before calling `WebRtcConnection::answer(offer_sdp, config).await`. Send the returned SDP to the browser as its answer. The answer contains the server's gathered ICE candidates.
3. Pass the returned `Arc<WebRtcConnection>` to the realtime channel's `start_session`. For cascaded voice, bind the shared `VoiceSession` to the voice channel and call `backend.attach(session, peer)`. Start the session concurrently with returning the answer so the peer can connect while the model starts.
4. For trickle ICE, resolve each client candidate to the same authenticated participant and call `peer.add_ice_candidate(candidate).await`. The host chooses the signaling routes. The GPT-Live example serves `POST /webrtc/offer` for offers, candidates and hangup.
5. When `peer.closed().await` returns, end the RoomKit session. An application can also hang up using `peer.close().await`.

The backend registers 48 kHz mono PCM16 input and output on the session. The realtime channel resamples for its model. Streamed synthesis supplies its own PCM16 sample rate. Outbound audio is paced in 20 ms frames, with up to 240 ms of queued PCM. Interruptions discard queued audio, and a response end pads its last frame. Audio already sent to the browser may still be in its jitter buffer.

## Deployment

Provide `WebRtcConfig` for each offer. Set its UDP bind address for the media network and supply STUN/TURN servers through `ice_servers`, including short-lived TURN credentials when needed. Set `relay_only` to require relayed candidates. The browser also needs its own ICE configuration and microphone permission on HTTPS or localhost. Authenticate offers and candidates at the host and keep raw SDP, candidates and TURN credentials out of logs. The configuration's debug output omits ICE servers.

For a local call, run `cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-mock`, open the displayed URL, select **WebRTC** and start the conversation. The example uses a loopback-only endpoint and echoes the microphone through the existing mock model.

The transport uses [webrtc-rs](https://github.com/webrtc-rs/webrtc) and [libopus](https://opus-codec.org/). Distributions that include the native codec must include its [license notice](LICENSE-OPUS).
