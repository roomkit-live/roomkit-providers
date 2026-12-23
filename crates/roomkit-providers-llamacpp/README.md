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
`max_tokens` limits a reply to 4096 tokens by default, reasoning included.
The local model's reasoning switch and effort go to its chat template.
The server and GPU probe inherit selected runtime settings such as library paths,
GPU selection, model cache locations and network proxies. Application credentials
and session-group keys stay in the parent process.

Run the example with a local file, optionally followed by a server executable:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example managed_gguf -- /models/local.gguf
```

## Chat on an HTTP server

Use `LlamaCpp::connect("http://localhost:8080/v1", "bolt")?` to chat with a
model already served under that alias. It uses the same streaming, tool calls
and reasoning settings as managed inference. The server stays up when the
RoomKit client closes. In the voice example set `LLM_BASE_URL` to the API base
and `LLM_MODEL` to the served alias. The speech endpoint is configured separately.

## Video frames

Enable the `vision` feature to use `LlamaCpp` as a RoomKit `VisionProvider`.
Use a multimodal model. For a managed local GGUF, pass `--mmproj` and the
matching projector path in `LlamaCppConfig::extra_args`. For an existing
HTTP server, load the projector on that server.

`analyze_frame` accepts packed `raw_rgb24` and `raw_bgr24` video frames.
It encodes one frame as JPEG in memory and sends it with the prompt to
the configured chat endpoint. A remote endpoint receives the image.
The optional response schema follows the same rules as chat. The returned
`VisionResult` contains the description and metadata for the model and usage.

## Speech from an HTTP server

Enable the `voice` feature to use `LlamaCppTtsProvider::new(base_url, model)`
with an existing llama-server that serves a speech model. It requests mono
PCM16 from `POST /v1/audio/speech` and reads the server's sample rate. A voice
channel can start playing the first phrase while its LLM is still writing.
In automatic mode RoomKit sends one request per approved sentence. Use
`TtsMode::Batch` if the server should receive one request for the whole reply.
Interrupting playback drops the active HTTP stream. The server keeps running.
One-shot synthesis buffers up to 32 MiB of PCM for its WAV. Use streaming for longer audio.

Select the TTS independently of the conversation model in the voice example:

```sh
TTS_PROVIDER=llamacpp TTS_BASE_URL=http://localhost:8081/v1 TTS_MODEL=drama3 \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio \
  --example voice_channel -- --sample-local-tts sample.wav
```

Use the same three variables with your usual `voice_channel --profile` command
to speak through a headset. A server on another machine can use its LAN address.

For a consistent Drama 3 speaker across separate requests, call
`tts.with_speaker_reference(&wav_bytes, transcript)?`. RoomKit includes the same
audio and exact transcript in every request, including the greeting and each
streamed phrase. In the example set `TTS_REFERENCE_WAV=/path/to/speaker.wav`
and put the transcript in `/path/to/speaker.txt`. Use a short, clean clip of
one speaker. The server needs a projector with a voice encoder. The
[LattifAI Drama 3 export](https://huggingface.co/LattifAI/Drama-3-GGUF)
provides one as `mmproj-drama3-q8_0.gguf` for llama-server's `--mmproj` option.

## Streaming recognition

With the `voice` feature, `LlamaCppSttProvider::new(base_url, model)?` implements
RoomKit's streaming STT interface. Use a llama-server with realtime transcription
support, such as a Voxtral Mini Realtime server. It accepts decoded mono PCM16
and emits cumulative partial words followed by a final transcript. Closing the input
commits the utterance. The example uses local energy VAD by default for this
provider. Select `VOICE_VAD=ten` for TEN-VAD. Voxtral detects the language.

```sh
export STT_PROVIDER=llamacpp STT_BASE_URL=http://localhost:8083/v1 STT_MODEL=voxtral
```

## System One decisions

`LlamaCppClassifier` implements RoomKit's `Classifier` interface for yes/no,
choice and score questions through `POST /v1/systemone`. Use
`LlamaCppClassifier::new(LlamaCppConfig::new(model))?` to manage a local
decision model, or `LlamaCppClassifier::connect(base_url, alias)?` for a
separately running server.

```sh
export CLASSIFIER=llamacpp CLASSIFIER_MODEL=LiquidAI/d1-2B-GGUF:Q8_0
```

The voice example uses the classifier to decide whether the assistant should
speak. On the headset a greeting or direct question can start the conversation
without a wake word. Ask the assistant to listen for a while to keep it quiet.
A direct question while listening can get one answer. Explicit permission to
speak again resumes normal conversation. Set `VOICE_ASSISTANT_NAME` to choose
the assistant’s name (default `Claude`). For an existing decision server, set `CLASSIFIER_BASE_URL` to its
API base including `/v1` and `CLASSIFIER_MODEL` to its served alias. Set
`CLASSIFIER_SERVER_BINARY` to override the managed decision executable independently. Chat,
recognition, synthesis and decisions can each use their own model and endpoint.
