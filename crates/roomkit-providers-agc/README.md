# WebRTC adaptive gain for RoomKit

`WebRtcAgcProvider::default()` applies WebRTC AGC2 with adaptive digital
gain and peak limiting. It runs on PCM frames without opening an audio device.
Use a separate stream ID per input and reset the stream when its source leaves.
The local audio provider re-exports this type under its `webrtc-agc` feature.
