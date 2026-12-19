# Amazon Nova 2.5 Sonic on Bedrock Runtime

`NovaSonicProvider` implements RoomKit's `RealtimeVoiceProvider` in Rust and
[Python](../../guide/python.md#amazon-nova-25-sonic). Each caller gets an
independent, signed HTTP/2 event stream to
[`amazon.nova-2-5-sonic`](https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-amazon-nova-2-5-sonic.html).
Bedrock processes the audio in the configured AWS region. The default is
`us-east-1`. To use Oregon, set `region` to `us-west-2`.

## Credentials

The application supplies AWS credentials with permission to invoke the model
(`bedrock:InvokeModel`). The AWS Rust SDK signs each request and its event stream.
[Bedrock API keys](https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys-reference.html)
cannot authorize bidirectional streams. The host should obtain fresh credentials
before creating a provider if the old ones have expired. Include the session
token when using temporary credentials.

```rust
use roomkit_providers_bedrock::{NovaSonicConfig, NovaSonicProvider};
use roomkit_realtime::{ConnectOptions, RealtimeVoiceProvider};

let mut config = NovaSonicConfig::new(access_key_id, secret_access_key);
config.session_token = session_token;
let provider = NovaSonicProvider::new(config)?;
let options = ConnectOptions {
    voice: Some("ambre".into()),
    system_prompt: Some("Réponds en français.".into()),
    ..ConnectOptions::default()
};
provider.connect(session.clone(), &options).await?;
// Use the usual RoomKit microphone, playback and tool callbacks.
provider.disconnect(&session).await?;
```

## Session behavior

- Audio is mono little-endian PCM16. Input defaults to 16 kHz and output to
  24 kHz. Each direction accepts 8, 16 or 24 kHz. The provider sends silence
  while the microphone is idle. Disconnect promptly to end a billable call.
- Choose a [voice](https://docs.aws.amazon.com/nova/latest/nova2-userguide/sonic-language-support.html)
  with `ConnectOptions.voice`. The default is `tiffany`. The local catalogue
  includes `ambre` and `florian` for French.
- Server voice activity detection is required. The `endpointing_sensitivity`
  setting in `provider_config` accepts `low`, `medium` (default) or `high`.
  When the caller interrupts, the speech-start callback lets RoomKit clear
  queued playback. An explicit interrupt discards remaining local output.
- Transcripts include user speech and finalized assistant sentences. The
  provider skips speculative assistant text. Token counts are increments
  since the previous usage report.
- Declare function tools at connection time. Return each result with the
  corresponding call ID. Interactive text enters as a user message. Silent
  text returns `NotSent`. Set system instructions at connection time.
- [Bedrock limits a stream to eight minutes](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_InvokeModelWithBidirectionalStream.html).
  A new connection starts a fresh conversation. There is no automatic history
  replay or live reconfiguration.

Run `cargo test -p roomkit-providers-bedrock --locked` to exercise the SDK with
an in-memory HTTP peer. These tests need no AWS account.
