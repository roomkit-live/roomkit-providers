# roomkit-providers-gradium

Gradium speech recognition and synthesis for RoomKit. Use either provider
independently in a voice channel. The example below uses the regional WebSocket
API and mono PCM16 for both directions.

```rust
use std::sync::Arc;
use roomkit::{ChannelError, VoiceChannelOptions};
use roomkit_providers_gradium::{
    GradiumSttConfig, GradiumSttProvider, GradiumTtsConfig, GradiumTtsProvider,
};

fn speech() -> Result<VoiceChannelOptions, ChannelError> {
    let key = std::env::var("GRADIUM_API_KEY")?;
    let mut stt = GradiumSttConfig::new(key.clone());
    stt.language = Some("en".into());
    let tts = GradiumTtsConfig::new(key);
    Ok(VoiceChannelOptions {
        stt: Some(Arc::new(GradiumSttProvider::new(stt)?)),
        tts: Some(Arc::new(GradiumTtsProvider::new(tts)?)),
        ..Default::default()
    })
}
```

## Recognition and turn boundaries

The recognizer sends mono PCM16 in 80 ms blocks at its input rate. It accepts
8, 16, 22.05, 24, 44.1 and 48 kHz. Set `language` on the configuration or
override it for one call. Batch transcription accepts decoded chunks and frames.

A nonempty partial transcript can interrupt playback. The default decision rule
looks at the two-second prediction horizon, using three consecutive steps above
0.5 and seven frames of model lookahead. New speech or a prediction at or
below the threshold restarts the count. The provider requests a flush, collects outstanding
text, and emits one final transcript when the matching acknowledgement arrives.
The socket then serves the next turn. [Gradium turn-taking guide](https://docs.gradium.ai/guides/recipes/turn-taking)

Set `connect_buffer_ms` to collect a minimum duration of audio before
opening the socket. Zero opens it on the first nonempty chunk. A shorter
recording still drains, and the original sample rate is preserved. Set
`input_format` to `pcm`. Decode WAV or Opus before passing audio to the client.

`json_config` extends the setup message. Its `language` and `delay_in_frames`
override the corresponding configuration fields. An explicit language on a
transcription call has the highest priority. `timeout_s` limits the wait for
the handshake, a response to live audio, the matching flush and final output.
The [Python example](../../guide/python.md#gradium-speech-recognition)
uses the same recognizer.

## Streaming synthesis

Give `synthesize_stream_input` the model's incremental text. It keeps split
words together and yields PCM as Gradium generates it. Dropping the stream on
an interruption releases the connection for that reply. `synthesize_stream`
takes a complete phrase and `synthesize` returns a complete audio clip. Output
defaults to mono PCM16 at 16 kHz. Set `voice_id` to choose a voice.
[Gradium streaming TTS guide](https://docs.gradium.ai/guides/recipes/llm-to-tts)

## Dialogue and Radio Orbite

Run the French two-host radio scene with `GRADIUM_API_KEY` in the environment.
The example writes `radio-orbite.wav` in the current directory.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gradium_dialogue
```

Use `TtsProvider::synthesize_dialogue` to render a script of `DialogueTurn`
lines to a mono WAV with duration and transcript. Pass a map from speaker
names to Gradium voice IDs. Two or three speakers share one
[Full-Duplex TTS](https://docs.gradium.ai/guides/full-duplex-tts) session.
The dialogue methods select that model automatically. The configured
single voice and model still apply to regular synthesis.

For a streaming PCM mix, check `supports_dialogue_streaming()`. Use
`synthesize_dialogue_stream` with a complete script (speakers in order of
appearance), or `synthesize_dialogue_stream_input` with a stream of complete
lines (declare the cast in the voices map, numbered in key order). Each
method produces one final marker on success. Dropping the stream cancels
the request. An invalid late line fails the stream even if audio has played.

`dialogue_events(turns, &voices, false)` interleaves the mix with timed words.
Pass `true` to receive one aligned track per speaker instead. Route each audio
event by `speaker` and preserve its silence. Word events identify the speaker
even during listener reactions. The event stream ends at server completion.

The default is 16 kHz. Set `output_format` to `pcm` for 48 kHz. On the
provider, use `with_turn_gap(6)?` (0 to 250 steps of 80 ms) and
`with_padding_bonus(-0.75)?` (-2 to 5) to adjust dialogue pauses.
Set a turn's `style` to a supported lowercase
[emotion](https://docs.gradium.ai/guides/conversation-tags) or leave it unset.
The provider passes inline reactions such as `[[oh wow]]` through in the text.

## Try it with a headset

Export the keys for the speech providers you select. The voice example uses a local LLM by default.
Set `STT_PROVIDER` and `TTS_PROVIDER` separately in the
[voice channel example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_channel/main.rs).
`GRADIUM_REGION` defaults to `us` and also accepts `eu`. `GRADIUM_VOICE_ID`
selects the voice, and `GRADIUM_VAD_THRESHOLD` and `GRADIUM_VAD_STEPS`
override the recognition defaults.

```sh
STT_PROVIDER=gradium TTS_PROVIDER=gradium cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel -- --profile
```

The profile timestamps the STT turn decision, its flush acknowledgement, the
first model text, the first synthesized PCM and the observed speaker output.
Every two seconds of microphone audio sent, it also reports the loudest block's
RMS amplitude (0 for digital silence, up to 32768 for PCM16) and the number of
server `step` or `vad` messages received. The first partial transcript gets a timestamp.
