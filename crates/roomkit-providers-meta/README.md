# Meta Muse speech recognition

`MetaSttProvider` implements RoomKit's `SttProvider` for the Meta Model API.
The default model is `muse-voice-transcribe-1.0`. Live audio uses the realtime
WebSocket. Finished clips use the WAV upload endpoint.

## Try two speakers on one microphone

Export `META_API_KEY`, then run the headset example from the repository root.

```sh
LANGUAGE_BIAS=French cargo run --locked -p roomkit-providers-examples \
  --features local-audio --example voice_channel -- --diarization
```

Take turns speaking into the same microphone. The example prints the room's
speaker name and transcript for each turn. While someone is talking, the terminal
shows a provisional caption on stderr. Only the final appears on stdout with a
speaker name. Add `--profile` immediately after `--diarization` to timestamp
speech start notifications, cumulative partials and final turns from the room. It needs no voice enrollment, LLM,
or TTS. To replay a recording, append its mono PCM16 WAV path to the command.

## RoomKit integration

```rust
let mut config = MetaSttConfig::new(api_key);
config.mode = MetaSttMode::Diarization;
config.language_bias = vec!["French".into()];
let provider = MetaSttProvider::new(config)?;
```

Attach the provider to a continuous `VoiceChannel`. Meta assigns speaker labels
within one stream. After a reconnect, RoomKit starts a new epoch. The first
speaker can therefore be called `Speaker A` in one connection and `Speaker A#1`
in the next. With the full headset assistant, select `STT_PROVIDER=meta` and
`VOICE_VAD=provider`. Set `VOICE_TRACE_TEXT=1` and use `--profile` to see the words.

The provider also supports `Endpointing` for continuous transcription and
`PushToTalk` for externally delimited utterances. Use Meta's language names
for hints. Segment timestamps are milliseconds from the start of the stream.

The WebSocket handshake carries the bearer token in its first frame. For wire diagnostics with a global trace subscriber, set `tungstenite=info` to keep frame contents out of logs.

[Meta realtime API](https://dev.meta.ai/docs/api-reference/voice/realtime)
