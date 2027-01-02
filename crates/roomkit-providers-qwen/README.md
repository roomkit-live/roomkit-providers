# Qwen Audio speech

Recognition, synthesis and voice cloning with the Qwen Audio 4 models on
QwenCloud. For duplex conversations with Qwen Audio Live, use
[`live::QwenLiveProvider`](../roomkit-providers-openai/README.md). For
Qwen3-TTS or Qwen3-ASR on your own machine, see the
[local models](../../guide/python.md#local-speech-synthesis).

An API key belongs to one region. Set `region` to `ap-southeast-1`
(Singapore, the default) or `cn-beijing`. Recordings can also be
transcribed in `eu-central-1`.

## Speech recognition

```rust
use roomkit_providers_qwen::{QwenAudioSTTConfig, QwenAudioSTTProvider};

let mut config = QwenAudioSTTConfig::new(std::env::var("DASHSCOPE_API_KEY")?);
config.language_hints = vec!["fr".into()];
config.vocabulary = [("RoomKit".into(), 5)].into();
let stt = QwenAudioSTTProvider::new(config)?;
```

`transcribe_stream` follows a microphone turn after turn with
`qwen-audio-4-asr-streaming` and marks the start and the end of each
sentence. Send mono or stereo PCM16 at a constant sample rate. A stream
stays open while nobody speaks.

`transcribe` sends a recording of up to five minutes to `qwen-audio-4-asr`:
PCM16, an inline file of up to 10 MB once encoded, or an HTTPS address the
service can read.

- The service sends interim text in Chinese, English, Japanese, Korean,
  Portuguese, Spanish and Indonesian. **In any other language, French
  included, a stream only returns complete sentences.**
- A result names its `language` only when `language_hints`, or the language of
  the call, are all among English, Spanish, Japanese, Korean, Portuguese and
  Chinese. The service labels French as English or Spanish.
- In a quiet room, background noise can start sentences that end without text.
  Set `near_field`, or `speech_noise_threshold` to 0.3, when speech starts
  drive your application.
- `diarize` names the speakers in `segments`. The service offers it for
  recordings, and by invitation for streams.
- `context` and `vocabulary` help with names and terms. `near_field` suits a
  phone or a headset.

## Speech synthesis

```rust
use roomkit_providers_qwen::{QwenAudioTTSConfig, QwenAudioTTSProvider};

let mut config = QwenAudioTTSConfig::new(std::env::var("DASHSCOPE_API_KEY")?);
config.language = Some("fr".into());
config.instructions = Some("Warm and unhurried".into());
let tts = QwenAudioTTSProvider::new(config)?;
```

Speech starts while the text is still being written. The service drops a
request that receives no text for 23 seconds, as when a model calls a slow
tool in the middle of its answer. The provider then speaks what it has and
continues with a new request. It keeps one connection for the next reply.
Dropping the audio stream cancels the reply.

`available_voices()` lists the 33 voices of `qwen-audio-4-tts` without a
connection. Each one speaks every language of the model, none is presented
as French. `list_voices` adds the voices the account cloned for the model.
Set `smart_normalization` to false for an earlier first sound, at the price
of a simpler reading of numbers and units.

## Voice cloning

```rust
use roomkit::voice::{DesignVoiceOptions, VoiceLibrary, VoiceLibraryAudio};
use roomkit_providers_qwen::{QwenVoiceLibrary, QwenVoiceLibraryConfig};

let mut config = QwenVoiceLibraryConfig::new(std::env::var("DASHSCOPE_API_KEY")?);
config.consent_established = true;
let library = QwenVoiceLibrary::new(&config)?;
let voice = library
    .replicate_voice(
        VoiceLibraryAudio::Path(&sample),
        VoiceLibraryAudio::Path(&consent),
        DesignVoiceOptions { name: Some("anna".into()), ..Default::default() },
    )
    .await?;
```

The service does not verify consent. **Cloning is refused until you declare,
with `consent_established`, that the person whose voice you clone agreed to
it outside of this library.** The consent recording stays a required
argument of RoomKit's contract, and it is neither sent, kept nor logged.

Use a clear recording of 10 to 20 seconds in WAV, MP3 or M4A, of at most
7 MB. A voice works with one model: set `target_model` to
`qwen-audio-4-live` for a voice of Qwen Audio Live. The service reviews each
new voice. `replicate_voice` waits up to `ready_timeout_s`, then returns the
voice with its `status` attribute: `OK` when it can speak, `DEPLOYING` while
the review lasts. Ask again with `get_voice`.

## Failures

A failed request is a `roomkit_ai::ProviderError`. `QwenAudioError::of`
finds the service's code in it. In Python, read `STTError.code` or the
message of a `ProviderError`. The service's free text can repeat what the
caller said and is dropped.

The tests run against local peers. They verify requests, events and
failures, not the audio quality or the access of an account.
