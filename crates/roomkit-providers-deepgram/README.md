# roomkit-providers-deepgram

The Deepgram speech-to-text provider for RoomKit. `DeepgramSttProvider`
implements `SttProvider`. Use `transcribe` for a recording or
`transcribe_stream` for partial and final transcripts as someone speaks.

```rust
use roomkit::{ChannelError, voice::{AudioChunk, SttAudio, SttProvider}};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider};

async fn transcribe(pcm: Vec<u8>) -> Result<String, ChannelError> {
    let config = DeepgramConfig::new(std::env::var("DEEPGRAM_API_KEY")?);
    let provider = DeepgramSttProvider::new(config)?;
    let audio = SttAudio::Chunk(AudioChunk::new(pcm.into()));
    Ok(provider.transcribe(audio, Some("en")).await?.text)
}
```

## Audio and transcripts

The snippet takes mono signed 16-bit little-endian PCM at 16 kHz.
`transcribe` also accepts an `AudioFrame` or an `AudioContent` with a URL
that Deepgram can fetch. `DeepgramConfig::new` defaults to `nova-2` and
English, with punctuation and smart formatting enabled. Pass `None`
for the language to use the configured one.

`transcribe_stream` accepts a stream of `AudioChunk`s. Check
`TranscriptionResult.is_final` before committing the words to a transcript.
A single utterance can contain several final segments. For a voice agent,
listen for `is_speech_start` to detect speech before any words are available,
and collect final segments until `is_speech_end` is true. Nova raises this
flag on `speech_final`, including a boundary with no new words. Set
`DeepgramConfig.endpointing` to choose how much silence ends the utterance. For noisy input, set
`utterance_end_ms` to also recognize a pause after the last finalized word.
The result carries the detected language when Deepgram reports it.

## Conversational turns with Flux

Select `flux-general-multi-v1.5` (55 languages) or `flux-general-en-v1.5`
for cross-turn context. The provider also accepts the explicit `-v1.0`
versions and the unversioned aliases `flux-general-multi` and `flux-general-en`.
[Deepgram chooses the version behind each alias](https://developers.deepgram.com/docs/flux/model-versions).
Set `DeepgramConfig.model` and
use `transcribe_stream`. The provider opens Deepgram’s v2 streaming API. The
multilingual model uses the requested language as a hint. Clear
`config.language` to let it detect the language automatically. Flux accepts
mono PCM at 8, 16, 24, 44.1 or 48 kHz.

`StartOfTurn` signals speech and `Update` revises the current transcript.
`EndOfTurn` carries the full, final text for the turn. Set `eot_threshold`
and `eot_timeout_ms` to tune the decision. Deepgram defaults to a confidence
threshold of 0.7 and a maximum silence of 5000 ms. Nova uses the separate
`endpointing` and `utterance_end_ms` options.
See [Deepgram’s turn detection settings](https://developers.deepgram.com/docs/flux/configuration).

## Microphone example

Export `DEEPGRAM_API_KEY` and run the
[microphone example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/stt_deepgram_mic/main.rs) from the repository root.
On Debian or Ubuntu, building the `microphone` feature requires `pkg-config`
and `libasound2-dev`.

```sh
STT_LANGUAGE=fr cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features microphone --example stt_deepgram_mic
```

The example defaults to French and prints each partial and final transcript.
Press Ctrl+C to receive the last words. Append `-- --pcm speech.pcm` to feed
a raw 16 kHz mono PCM16 recording through the same stream.

## Voice agents

`DeepgramAgentProvider` implements `roomkit_realtime::RealtimeVoiceProvider`.
Create it with `DeepgramAgentProvider::new` and a `DeepgramAgentConfig`.
Choose the listen, think and speak stages independently. Reconfigure the prompt, tools or speech provider while the session stays open.
See the [Python setup](../../guide/python.md#deepgram-voice-agent-and-elevenlabs-agents)
for the matching Python API.
