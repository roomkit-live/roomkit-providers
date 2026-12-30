# Vosk speech recognition

This crate runs [Vosk](https://alphacephei.com/vosk/) in the application process,
on CPU. Audio never leaves the machine. Vosk hears speech as it comes, finds the
end of each utterance by itself, and can listen for a list of phrases alone: that
is where it is at its best.

| Rust | Python |
| --- | --- |
| `VoskSttProvider` | `roomkit_providers.stt.vosk.VoskSTTProvider` |

## Which recognizer to choose

Vosk with a list suits fixed commands and short answers. For free speech, prefer
[TinyASR](../roomkit-providers-tinyasr/README.md#speech-recognition), which makes
half as many errors. Both heard the same French recordings, on a Mac:

| | Vosk, with a list | Vosk, free | TinyASR |
| --- | --- | --- | --- |
| "Oui", real voices | 55 of 59 | 56 of 59 | 52 of 59 |
| "Non", real voices | 45 of 59 | 46 of 59 | 32 of 59 |
| Commands of one word, real voices | 169 of 185 | 112 of 185 | 74 of 185 |
| Commands of an application, macOS voices | 179 of 198 | 90 of 198 | 97 of 198 |
| The same commands over chatter, at 10 dB | 70 of 110 | 18 of 110 | 38 of 110 |
| Word error rate of 94 read sentences (FLEURS) | | 16.9% | 7.9% |

The words of real voices were cut out of sentences ([Multilingual Spoken Words
Corpus](https://mlcommons.org/datasets/multilingual-spoken-words/)), which is
harder than a command said on purpose. No phone was tried. The lists had 36
phrases for the commands and 23 for the answers, with `min_confidence` at 0.93.

## Library and model

The code of Vosk and the model below are under the Apache License 2.0. The crate
links no library: name `libvosk` when you create the provider.

- **macOS, Linux and Windows**: the [`vosk` wheel](https://pypi.org/project/vosk/)
  holds it, and so do the archives of the [releases](https://github.com/alphacep/vosk-api/releases).
- **Android**: put `libvosk.so` of the [`com.alphacephei:vosk-android`](https://repo.maven.apache.org/maven2/com/alphacephei/vosk-android/)
  archive among the native libraries of the application, and name it `libvosk.so`.

Download the small French model (41 MB), or [another language](https://alphacephei.com/vosk/models):

```sh
curl -fLO https://alphacephei.com/vosk/models/vosk-model-small-fr-0.22.zip
echo "cabf6180e177eb9b3a9a9d43a437bd5e549f3a7d09525e5d69a3fed787be12ad  vosk-model-small-fr-0.22.zip" | shasum -a 256 -c
unzip vosk-model-small-fr-0.22.zip
```

## Listen for phrases

```rust,no_run
use roomkit::voice::{SttAudio, SttProvider};
use roomkit_providers_vosk::{VoskSttOptions, VoskSttProvider};

async fn recognize(audio: SttAudio) -> Result<String, roomkit::ChannelError> {
    let options = VoskSttOptions {
        phrases: ["oui", "non", "je confirme"].map(String::from).to_vec(),
        min_confidence: 0.93,
    };
    let stt = VoskSttProvider::new("/opt/vosk/libvosk.so", "vosk-model-small-fr-0.22", &options)?;
    let result = stt.transcribe(audio, None).await;
    stt.close().await?;
    Ok(result?.text)
}
```

Python finds the library in the package that the extra installs:

```sh
pip install 'roomkit-providers[vosk]'
```

```python
from roomkit_providers.stt.vosk import VoskSTTProvider

stt = VoskSTTProvider(
    "vosk-model-small-fr-0.22", phrases=["oui", "non", "je confirme"], min_confidence=0.93
)
```

Leave `phrases` out for free speech. With a list:

- An utterance with any other word is heard as nothing. The text can still hold
  several phrases, or the words of several mixed: compare it with the phrases that
  you expect.
- Write the words as the model does. Loading fails on a word that it does not know,
  which Vosk itself would silently leave out.
- The model must be a small one. The large ones hold a fixed graph and refuse a list.
- The fewer the phrases, the easier it is to take something else for one of them.
  Add phrases that sound close to yours, and ignore them when they come.

`min_confidence` drops an utterance when Vosk is less sure of one of its words.
Vosk gives 0 to 1, and the result carries the lowest as its `confidence`.

**A short word is a weak confirmation.** With 23 phrases and `min_confidence` at
0.93, Vosk still heard "oui" in 9 of 510 recordings of other words, such as "veille",
"huit" and "nuit". Ask for a longer phrase or a touch before an action that cannot
be undone.

## Audio

Give it mono 16 kHz PCM16. The model loads on warmup or first speech, and the
streams share it. A streaming voice channel gets previews, then a final result with
`is_speech_end` after each silence. A result without text withdraws a preview that
was not confirmed.

## Tests

The tests run over `tests/fake_vosk.c`, a small library with the same C interface.
For the real one, record a mono 16 kHz PCM16 WAV that says "Je confirme", then run:

```sh
VOSK_LIBRARY=/path/to/libvosk.so VOSK_MODEL_DIR=/path/to/vosk-model-small-fr-0.22 \
VOSK_WAV=/path/to/je-confirme.wav \
cargo test --locked -p roomkit-providers-vosk -- --ignored
```
