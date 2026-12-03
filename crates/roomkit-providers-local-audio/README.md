# Local audio

`LocalAudioBackend` opens a CPAL microphone and speaker when a realtime session starts. The session exchanges mono, little-endian PCM16. The transport publishes the negotiated input and output rates so the channel can convert each direction independently. On Debian and Ubuntu the build needs `pkg-config` and `libasound2-dev`.

`LocalAudioOptions` selects the system defaults or devices by name, ID, or index. Capture defaults to 16 kHz, playback to 24 kHz, and the requested block size to 20 ms. Playback starts after 120 ms of buffered audio, at the end of a short response, or after 100 ms without another packet. Sessions sharing this transport share microphone capture and take turns on the physical speaker. Interrupting or disconnecting a session discards its queued audio. Disconnecting the last session releases both devices.

The microphone is muted during playback by default. With a headset, set `mute_mic_during_playback` to `false` for full duplex. Played-frame observers receive the actual speaker block, including silence, and the number of provider bytes it contains. Observers must keep up with the device.

From the repository root, run the offline echo with a headset:

```sh
cargo run --locked -p roomkit-providers-examples --example gpt_live --features local-audio -- --local-mock
```

Use `--local` with `OPENAI_API_KEY` set to talk to OpenAI. Ctrl-C ends the call.
