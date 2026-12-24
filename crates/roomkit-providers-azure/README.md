# Azure MAI speech recognition

Use a Microsoft Foundry resource with a [MAI streaming transcription deployment](https://learn.microsoft.com/en-us/azure/ai-services/speech-service/mai-transcribe-2-streaming-realtime).
Set `AZURE_MAI_ENDPOINT` to the HTTPS resource root and `AZURE_SPEECH_KEY`
to its key. Override `deployment` if you named it differently from
`MAI-Transcribe-2-Streaming`.

```rust
use roomkit_providers_azure::{AzureMAISTTConfig, AzureMAISTTProvider};

let config = AzureMAISTTConfig::new(
    std::env::var("AZURE_MAI_ENDPOINT")?,
    std::env::var("AZURE_SPEECH_KEY")?,
);
let stt = AzureMAISTTProvider::new(config)?;
```

The [Python integration](../../guide/python.md#azure-mai-speech-recognition)
uses the same Rust implementation. Omit `language` to detect the language.
A per-call hint takes precedence over the configured hint. Regional tags
such as `fr-CA` select the base language `fr`.

Use local voice activity detection to delimit utterances. The first nonempty
PCM block opens a WebSocket. The provider sends mono PCM16 at 16 or 24 kHz,
commits once at the end of the utterance and waits for the final transcript.
Replace the displayed text on each partial result. Only a completed result
is final. The default handshake and final timeouts are each 10 seconds.

If capture fails after audio was sent, keep consuming the stream. It can
yield a final transcript before returning the original input error. Handle
service failures as `AzureMAISTTError` in Rust and `STTError` in Python.

## Speech synthesis

`AzureSpeechTTSProvider::new(AzureSpeechTTSConfig::new(key, region))`
uses the regional Speech resource. To use a custom synthesis endpoint,
supply its full HTTPS URL and clear the region. The provider escapes
text before applying the selected voice, style and speaking rate in SSML.

Python exposes both types in `roomkit_providers.tts.azure_speech`.
Pass `api_key=` and either `region=` or `endpoint=`.
