# roomkit-providers-mistral

The Mistral model provider of RoomKit Providers, on Mistral's chat
completions.

- `Mistral`, a provider for Mistral's models: Python's `MistralAIProvider`.
  It answers a request whole (`generate`), as a stream of events
  (`generate_structured_stream`) or of text (`generate_stream`), and lists
  the models its endpoint serves (`list_models`), on Mistral's endpoint or
  behind a `server_url`;
- `MistralConfig`, what the provider is configured with. It is the
  `MistralConfig` of RoomKit's Python implementation: the same names, the
  same defaults, and the JSON it gives with `model_dump(mode="json")`, read
  and written;
- the wire cases the provider is held to
  (`tests/fixtures/python_mistral_cases.json`): what RoomKit's Python
  provider sends and reads, case by case, captured with
  `scripts/mistral_cases.py`. Every case is replayed against the provider
  through a local fake of the endpoint.

```rust
use roomkit_providers_mistral::{Mistral, MistralConfig};

fn provider() -> Result<Mistral, roomkit_ai::ProviderError> {
    Mistral::new(MistralConfig {
        reasoning_effort: Some("high".to_owned()),
        ..MistralConfig::new("placeholder-not-a-key")
    })
}
```

## Model discovery

`available_models()` uses the generated RoomKit catalogue. The
`mistral-large-latest` alias points to Large 4. The provider adds the
[Mistral 5](https://docs.mistral.ai/resources/release-notes/2026-12-17-mistral-5-nano-and-flash-public-preview)
capabilities and minimum reasoning effort for the short IDs
`mistral-5-nano` and `mistral-5-flash` and the versioned IDs
`mistral-5-0-nano` and `mistral-5-0-flash`.

`list_models()` returns the endpoint's IDs, including fine-tunes. It uses
reported names, context lengths, vision and tool support, then fills gaps
from the exact local entry. Only the offline catalogue supplies prices and
reasoning floors.

## What it sends

- Every generation is asked as a stream, `/v1/chat/completions`, a whole
  answer folded from it, the key as a bearer token. A request is sent once,
  and waits up to 300 seconds for each step: the mistralai SDK RoomKit's
  provider runs on tries none again, and RoomKit sets no timeout of its
  own.
- The body is written as the SDK writes it: its members in the SDK's
  order, each message as the SDK's model of its role writes it back, an
  assistant message with `prefix: false` and each of its calls with its
  `type` and its `index`. The conversation is RoomKit's chat rendering,
  each tool message naming its tool.
- A turn's reasoning effort overrides the configuration. Mistral 5 Nano
  and Flash take `low`, `high` and `max`. RoomKit maps `none`, `minimal`
  and `medium` to `low`, and `xhigh` to `high` on these models. An unset
  effort leaves the model default intact.
- A response schema goes strict, as `response_format`; one asked beside
  tools is refused before any request. On Mistral's own endpoint, a tool
  name Mistral refuses (a colon, say) fails before any request; behind
  another server URL the server decides.

## What it reads

- Each chunk as the SDK reads it: one that lacks what the SDK requires
  (an id, a model, choices, a choice's index, delta or finish reason, a
  call's function name or arguments) fails the stream; a content part the
  SDK does not read as its type is left out.
- Text, reasoning in `<think>` tags or in typed parts of reasoning, as it
  comes; the calls folded across the chunks, an id the SDK writes `"null"`
  read as none; the finish in the contract's words, `model_length` as a
  cut answer.
- Usage as the contract's counters, the cached prompt tokens apart from
  the fresh input.
- A 2xx answer that says it is no stream of events fails, as the SDK reads
  none from it.

## Not covered

The SDK's Azure and Google Cloud clients, embeddings and OCR stay RoomKit's
Python's for now.

The listing replays also check the extra metadata returned for hosted
and custom models. Two other cases are named. A listing that fails raises the SDK's own error in
Python, which no provider reproduces; this one fails with a
`ProviderError`. An empty key goes in its header as it is written, as
Anthropic's provider sends a request's key; Python's HTTP client refuses
that header on a wire.

## Voxtral speech

`VoxtralSTTConfig::new(key)` selects Mini 3.1 for files and realtime audio.
Set `model` to `voxtral-small-transcribe-3-1` for Small. The separate
`realtime_model` setting controls microphone streams. Mini Realtime 3.1
requests a flush at each detected turn end. The provider waits at most
`final_wait_ms` for late words while the microphone stays connected.

For speaker labels, set `turn_detection = None` and `diarize = true`.
Optionally put named clips in `speaker_references`. In a file, adjacent
segments from the same speaker merge. Live, a change of speaker or a
pause of `diarized_pause_ms` commits the previous speaker's words.

`VoxtralTTSProvider::new(VoxtralTTSConfig::new(key))` produces 24 kHz
PCM16 from Mini TTS events and WAV from complete requests. Override
`voice` or `model` on the configuration before construction.
See [model selection](../../guide/voice-updates.md#voxtral-in-rust).
