# Local audio

`LocalAudioBackend` opens a CPAL microphone and speaker when a realtime session starts. The session exchanges mono, little-endian PCM16. The transport publishes the negotiated input and output rates so the channel can convert each direction independently. On Debian and Ubuntu the build needs `pkg-config` and `libasound2-dev`.

`LocalAudioOptions` selects the system defaults or devices by name, ID, or index. Capture defaults to 16 kHz, playback to 24 kHz, and the requested block size to 20 ms. Playback starts after 120 ms of buffered audio, at the end of a short response, or after 100 ms without another packet. Sessions sharing this transport share microphone capture and take turns on the physical speaker. Interrupting or disconnecting a session discards its queued audio. Disconnecting the last session releases both devices.

The microphone is muted during playback by default. With a headset, set `mute_mic_during_playback` to `false` for full duplex. Played-frame observers receive the actual speaker block, including silence, and the number of provider bytes it contains. If observers fall behind, the device continues playing and skips notifications. Each delivered frame reports the cumulative `rendered_samples` count for its session.

A channel using a pipeline echo canceller receives the physical speaker block for each
attached microphone session. Playback progress and the end of a reply belong to the
session playing that reply. With a transport-level canceller configured, the backend
advertises native AEC and handles capture and reference itself.

From the repository root, run the offline echo with a headset:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live --features local-audio -- --local-mock
```

Use `--local` with `OPENAI_API_KEY` set to talk to OpenAI. Ctrl-C ends the call.

## Replay audio from before session start

Run the local GPT-Live example with a headset and `OPENAI_API_KEY` set:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live --features local-audio -- --local-replay
```

Speak when prompted. The microphone records three seconds before the session opens.
GPT-Live receives the phrase from the mark and then the live microphone audio in order.
Use `--local-replay-mock` to hear the same sequence as a local echo.
The shared microphone uses 48 kHz by default in this example. Set `AUDIO_INPUT_RATE`
to a rate supported by your input device.

On macOS every application shares the rate of a microphone, so RoomKit keeps the one
in use: a session publishes it, and a mono shared microphone converts it to its own.
Another application may still change it, which stops the audio without an error. Call
`start` on a shared microphone every few seconds while you listen: it reopens a device
that failed or delivered nothing for three seconds, and leaves a working one alone.

In an application, start a `LocalMicSource` and take `mic.mark()` when speech begins.
Create the transport using `LocalAudioBackend::with_capture_source(options, mic.clone())`.
Pass `serde_json::to_value(mark)?` as `"capture_since"` in `StartSessionOptions.metadata`.
The transport subscribes during session admission and detaches when that session ends.
Other consumers can subscribe to the same microphone independently. The application
owns the source and calls `mic.stop()` when it has finished listening.

## Acoustic echo reference

To record the native canceller in the `voice_channel` example, add
`AEC=webrtc DEBUG_TAPS_DIR="$HOME/roomkit-audio"` to its environment.
Each run prints its take directory. Compare the original microphone in
`00_transport_raw` with the echo-cancelled microphone in `01_raw`. The
`08_aec_reference` WAV contains the rendered speaker samples supplied to the
canceller at the microphone rate, padded with silence when no samples were
available. These taps share the microphone block boundaries. The reference
represents digital playback at the canceller input, before acoustic travel time.
If the microphone stalls while playback continues beyond the diagnostic buffer,
the backend reports the discontinuity and resumes from the current playback block.

Applications subscribing directly with `on_aec_tap` should return promptly.
The backend delivers each pair before the corresponding processed microphone
block. The channel sends diagnostic file writes to a bounded background writer.
If the disk falls behind, the writer logs the end of the capture and voice continues.

Set `LocalAudioOptions::aec` to a shared `AecProvider` and disable
`mute_mic_during_playback` for a duplex speakerphone. The transport feeds
each session the PCM actually rendered by the device, including priming and
silence, converted to the microphone rate. Captured audio reaches that
session after processing. A shared microphone's replay buffer retains raw PCM.

The canceller runs for the whole session, also while the microphone is muted,
gated or half-duplex. If the application falls behind the devices and audio is
dropped, silence replaces what only one side lost. The echo of the next reply
is then cancelled as before.

Enable `webrtc-agc` for standalone WebRTC AGC2 through the RoomKit pipeline.
Pass `Arc::new(WebRtcAgcProvider::default())` as `AudioPipelineConfig.agc`.
The adaptive digital controller uses Sonora's default speech and noise settings and its limiter.
Use mono or stereo PCM16 at 8, 16, 32, 44.1, or 48 kHz. Each stream has
independent state. WebRTC processes contiguous 10 ms blocks across microphone
callbacks. A callback ending partway through a block returns those samples with
the last measured gain (unity at startup), limited to preserve peaks. At 8 and
44.1 kHz the provider also applies WebRTC's measured block gain to the original
samples to preserve their timing across callbacks.
A backend with native AGC bypasses the stage.

Enable the optional `webrtc-aec` feature for `WebRtcAecProvider`, backed by
Sonora's Rust implementation of WebRTC AEC3. `WebRtcAecProvider::new(None)`
uses device timestamps; pass a fixed delay in milliseconds when calibrated.
