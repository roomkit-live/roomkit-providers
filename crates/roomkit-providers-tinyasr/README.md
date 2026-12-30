# TinyASR wake phrases and speech recognition

This crate runs [TinyASR](https://github.com/dkaraush/tinyasr) in the application
process, on CPU. The engine is plain Rust: there is no C++ library, inference
server or Python runtime to install. Audio never leaves the machine.

| Rust | Python | Role |
| --- | --- | --- |
| `TinyAsrWakeWordDetector` | `roomkit_providers.pipeline.wake.TinyAsrWakeWordDetector` | Waits for French phrases chosen at run time |
| `TinyAsrSttProvider` | `roomkit_providers.stt.tinyasr.TinyAsrSTTProvider` | Transcribes complete utterances, with previews |

## Weights

The code and the [weights](https://huggingface.co/TelegramMessenger/TinyASR) are
under the Apache License 2.0, which allows commercial use.

```sh
cargo run --release --locked -p roomkit-providers-local-models -- download tinyasr-fr-de
cargo run --release --locked -p roomkit-providers-local-models -- path tinyasr-fr-de
```

The directory holds `fr-de.tzf` (37 MB) and `silero_vad.onnx`. `tinyasr-en-es-it-pt`
recognizes English, Spanish, Italian and Portuguese. Without this repository,
download the files and decompress them:

```sh
hf download TelegramMessenger/TinyASR models/fr-de.tzf.gz models/silero_vad.onnx.gz --revision 0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239 --local-dir tinyasr
gunzip tinyasr/models/*.gz
```

## Wake phrases

```rust
use roomkit::voice::{WakeWordListener, WakeWordListenerOptions};
use roomkit_providers_tinyasr::{TinyAsrWakeWordConfig, TinyAsrWakeWordDetector};
use std::sync::Arc;

let detector = TinyAsrWakeWordDetector::french(
    model_dir,
    &["salut marcel"],
    &TinyAsrWakeWordConfig::default(),
)?;
let listener = WakeWordListener::new(microphone, Arc::new(detector), WakeWordListenerOptions::default());
let wake = listener.listen().await?;
// Pass wake.session_metadata() to the session: it replays the phrase and the request.
```

```python
from roomkit_providers.pipeline.wake import TinyAsrWakeWordDetector

detector = TinyAsrWakeWordDetector.french(["salut marcel"], directory="tinyasr/models")
```

Voice activity detection runs all the time. While someone speaks, the last four
seconds are transcribed about three times a second and the sound of the words is
compared with each phrase. A phrase counts once its last word is over and a second
reading agrees. Frames are mono or stereo PCM16 at any rate.

Prefer a phrase of two words or more. One with fewer than five sounds is refused,
because it occurs by chance in ordinary speech. Raise `max_distance` to accept
looser pronunciations, at the cost of more false wakes. `boost` is how strongly
recognition favors the phrases: lower it if similar names wake the detector.

### Compared with Kroko

Both detectors heard the same audio, with their default settings and five phrases:
360 clips that hold a phrase and 288 that hold a similar one, from the 18 French
voices of macOS, without noise and over chatter at 10 and 5 dB. These clips were
not used to choose the settings. The false wakes were counted over 2.2 hours of
read French (FLEURS), half of which served to choose the settings. CPU and memory were measured on an Apple M5 Max.

| | TinyASR | [Kroko](../roomkit-providers-sherpa-onnx/README.md#wake-phrases) |
| --- | --- | --- |
| Terms of the weights | Apache-2.0 | Noncommercial |
| Phrases heard, no noise | 99 of 120 | 95 of 120 |
| Phrases heard, 10 dB | 58 of 120 | 55 of 120 |
| Phrases heard, 5 dB | 42 of 120 | 26 of 120 |
| Median time from the start of the phrase | 0.8 to 1.1 s | 1.0 to 1.7 s |
| Woken by a similar phrase | 76 of 288 | 20 of 288 |
| False wakes in 2.2 h of other speech | 0 | 0 |
| One CPU core, in silence / during speech | 0.1% / 17% | 5% / 5% |
| Memory | 108 MB | 265 MB |

TinyASR confuses similar names more often. "Salut Marcelin" wakes both detectors
when they wait for "salut marcel", but "Et Marcel" and, in noise, "Salut Martial"
wake this one alone. Choose a phrase that resembles nothing said around the
microphone. Very short phrases such as "dis siri" are often missed by both.
Synthetic voices are no substitute for a trial with the people and the microphone
of your application.

## Speech recognition

```rust,no_run
use roomkit::voice::{SttAudio, SttProvider};
use roomkit_providers_tinyasr::{TinyAsrSttOptions, TinyAsrSttProvider};

async fn recognize(audio: SttAudio) -> Result<String, roomkit::ChannelError> {
    let options = TinyAsrSttOptions { language: "fr".into(), ..Default::default() };
    let stt = TinyAsrSttProvider::new("models/fr-de.tzf".into(), &options)?;
    let result = stt.transcribe(audio, None).await;
    stt.close().await?;
    Ok(result?.text)
}
```

```python
from roomkit_providers.stt.tinyasr import TinyAsrSTTProvider

stt = TinyAsrSTTProvider("tinyasr/models/fr-de.tzf", language="fr")
```

Give it mono 16 kHz PCM16. The model loads on warmup or first speech, and
utterances of several streams run at the same time. The recognizer does not detect
the language: name one that the pack holds, in the options or for one call. `auto`
and `multi` keep the language of the options.

In a voice channel with a local VAD, RoomKit's streaming adapter replays growing
prefixes for previews and decodes the complete utterance at the end.

On 250 French clips of FLEURS the word error rate was 8.5%, against 9.8% for the
streaming Kroko export and 4.6% for Cohere Transcribe 2 Nano with
[MLX Audio](../roomkit-providers-mlx-audio/README.md). A clip took about 35 ms on
an Apple M5 Max with the default four threads.

## Real speech tests

Record a mono 16 kHz PCM16 WAV that begins with "Salut Marcel", then run:

```sh
TINYASR_MODEL_DIR=/path/to/tinyasr-fr-de TINYASR_WAV=/path/to/sample.wav \
cargo test --locked -p roomkit-providers-tinyasr -- --ignored
```

The engine is a [copy of its repository](../../vendor/tinyasr/README.md), until a
release under the Apache license is on crates.io.
