# ElevenLabs text-to-speech

`ElevenLabsTtsProvider` implements RoomKit's `TtsProvider`. Use `synthesize` for an `AudioContent` data URL or `synthesize_stream` for incremental audio from one text string. Both take a per-call voice override. The stream ends with an empty final chunk after a successful response.

The default model is `eleven_multilingual_v2`, the default voice is Rachel, and the default output is MP3. Set `output_format` to `pcm_16000` for 16 kHz mono PCM16. HTTP synthesis supports the previous turns of a voice session. Pass a `TtsContext` to the stream and call `release_context` when its session ends. Streaming text input and scripted dialogue are outside this implementation.

With `ELEVENLABS_API_KEY` exported, run the [speaker example](examples/tts_elevenlabs_speaker/main.rs):

```sh
cargo run -p roomkit-providers-elevenlabs --example tts_elevenlabs_speaker -- "Hello, this is RoomKit."
```

Playback uses FFmpeg's `ffplay` on the path. Set `ELEVENLABS_VOICE_ID` to override the voice, or write the audio to a PCM file with `--stdout` before the text.

Run the example with `--check` to validate the stream against a local server using neither a key nor an audio device.
