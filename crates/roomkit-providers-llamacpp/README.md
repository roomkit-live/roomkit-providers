# llama.cpp

`LlamaCpp` runs a GGUF model locally. Pass a file path or a Hugging Face
reference such as `unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M`. The first
call installs the pinned llama.cpp release for this machine, verifies its
SHA-256 and starts a server on loopback. A reference lets llama-server
download and cache the model. A local file and a cached build work offline.
Set `binary` to use a particular executable, including a build required by
a model's architecture. A bare executable name is resolved on PATH; use an explicit
path to run an executable from another directory. The server must support the model and its chat template.

```rust,no_run
use roomkit_ai::AiProvider;
use roomkit_providers_llamacpp::{LlamaCpp, LlamaCppConfig};

# async fn run() -> Result<(), roomkit_ai::ProviderError> {
let ai = LlamaCpp::new(LlamaCppConfig::new("/models/local.gguf"))?;
ai.start().await?;
let models = ai.list_models().await?;
ai.close().await;
# Ok(()) }
```

Clones share one child. Closing it releases its model; a later request can
start it again. Inference, model listing and streamed tool calls use Chat
Completions. Size the context for messages, tool declarations and results.
The local model's reasoning switch and effort go to its chat template.
The server and GPU probe inherit selected runtime settings such as library paths,
GPU selection, model cache locations and network proxies. Application credentials
and session-group keys stay in the parent process.

Run the example with a local file, optionally followed by a server executable:

```sh
cargo run -p roomkit-providers-llamacpp --example managed_gguf -- /models/local.gguf
```

## Chat on an HTTP server

Use `LlamaCpp::connect("http://localhost:8080/v1", "bolt")?` to chat with a
model already served under that alias. It uses the same streaming, tool calls
and reasoning settings as managed inference. The server stays up when the
RoomKit client closes. In the voice example set `LLM_BASE_URL` to the API base
and `LLM_MODEL` to the served alias. The speech endpoint is configured separately.

## Speech from an HTTP server

Enable the `voice` feature to use `LlamaCppTtsProvider::new(base_url, model)`
with an existing llama-server that serves a speech model. It requests mono
PCM16 from `POST /v1/audio/speech` and reads the server's sample rate. A voice
channel can start playing the first phrase while its LLM is still writing.
Interrupting playback drops the active HTTP stream. The server keeps running.
One-shot synthesis buffers up to 32 MiB of PCM for its WAV. Use streaming for longer audio.

Select the TTS independently of the conversation model in the voice example:

```sh
TTS_PROVIDER=llamacpp TTS_BASE_URL=http://localhost:8081/v1 TTS_MODEL=drama3 \
  cargo run -p roomkit-providers-examples --features local-audio \
  --example voice_channel -- --sample-local-tts sample.wav
```

Use the same three variables with your usual `voice_channel --profile` command
to speak through a headset. A server on another machine can use its LAN address.
