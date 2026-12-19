# roomkit-providers-livekit

Connect a RoomKit conference to a LiveKit server. The bot joins over WebRTC with automatic subscription disabled. RoomKit chooses the tracks to receive. Each microphone has its own speech recognition lane and an authenticated participant ID, including when two people speak at once.

## Configure a conference

On the application server, set `LIVEKIT_URL` to the signalling endpoint and set `LIVEKIT_API_KEY` and `LIVEKIT_API_SECRET` from your secret manager. Use `wss://` outside a local test. The example reads these variables. In your application, pass all three settings explicitly in `LiveKitConfig`. Keep the server credentials private. Return only the short-lived access for the authenticated participant to their client.

```rust
use roomkit::{ConferenceChannel, ConferenceChannelOptions, framework_aware, model::ChannelId};
use roomkit_providers_livekit::{LiveKitConferenceBackend, LiveKitConfig};
use std::sync::Arc;

let backend = Arc::new(LiveKitConferenceBackend::new(LiveKitConfig {
    url: Some(std::env::var("LIVEKIT_URL")?),
    api_key: Some(std::env::var("LIVEKIT_API_KEY")?),
    api_secret: Some(std::env::var("LIVEKIT_API_SECRET")?),
    ..LiveKitConfig::default()
})?);
let channel = ConferenceChannel::new(
    ChannelId::new("meeting")?,
    backend,
    ConferenceChannelOptions {
        stt: Some(recognizer),
        tts: Some(synthesizer),
        ..ConferenceChannelOptions::default()
    },
)?;
kit.register_channel(framework_aware(channel.clone()))?;
```

Attach the channel to a room and call `ensure_participant` before `channel.mint_access`. The [complete example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/media/livekit_conference/main.rs) also enables interruption and sends a spoken host message with `kit.post`.

- Access lasts 15 minutes by default. Participant grants control the microphone, camera, screen, screen audio, subscription, visibility and moderation. A bot can change media permissions without rejoining. Changing moderator access requires a new token and session.
- The server must permit remote unmute before you set `remote_unmute`. Set `sip_gateway` only for deployments with SIP routing. RoomKit can trust a `sip.phoneNumber` attribute only when LiveKit identifies the participant as SIP.
- Input defaults to 48 kHz mono. Playback uses the first nonempty PCM16 chunk's format for the session and queues 300 ms by default. An interruption clears the bot's queue. The receiving client can still play packets already in flight.
- The backend reports active speakers, connection quality, mute changes and unexpected bot departures. The channel can rejoin after a disconnect. A room transfer, unverifiable token refresh or overflow of the 512 pending notifications ends the session. The reason includes the number and types of undelivered notifications. Speaker and quality updates can be skipped under load. Closing the bot leaves guests in the room. Delete the room explicitly or opt into `close_room_on_detach` when the application owns it.
- Subscribed video arrives as packed RGB24 for the vision pipeline. Bot video publishing and end-to-end encryption are unsupported.

## Check admission offline

The native LiveKit SDK needs a C++ toolchain and obtains its WebRTC build on first compilation. Linux builds also need pkg-config and GLib development headers (on Ubuntu, install `pkg-config` and `libglib2.0-dev`). This example starts a loopback RoomService, signs tokens with disposable credentials and checks the listener's permissions.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features conference --example livekit_conference
```

## Check audio on a test server

Use a dedicated test deployment with the three LiveKit variables above. The check creates a new room, transmits both input files and the bot's reply to that server, prints the transcripts and deletes the test room. Use non-sensitive samples that you have permission to share.

The example uses local [Sherpa-ONNX speech models](../roomkit-providers-sherpa-onnx/README.md). Review their terms, including the noncommercial restriction on the legacy Kroko export. Set `SHERPA_STT_MODEL_DIR` to the extracted French Kroko directory containing the encoder, decoder, joiner and tokens. Set `KOKORO_MODEL_DIR` to the extracted multilingual Kokoro v1.0 INT8 directory containing `model.int8.onnx`, `tokens.txt` and `voices.bin`. Set `BOT_REPLY` to several sentences in French so the second guest has time to interrupt.

Supply two distinct short French utterances, one per mono 16 kHz PCM16 WAV, each under 20 seconds.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features conference --example livekit_conference -- \
    --live alice.wav bob.wav
```

The example checks each transcript's track and sender, detects audible audio at Alice's receiver, then checks the interruption by Bob and the return to silence. It removes Alice's track, revokes the bot's publishing right, mutes Bob and removes the bot from the server. A fresh bot must recover Bob's lane. Both clients must remain connected when RoomKit closes.
