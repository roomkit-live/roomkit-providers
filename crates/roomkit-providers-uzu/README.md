# Local chat with Uzu

On an Apple Silicon Mac running macOS 27 or later, the RoomKit provider embeds Uzu and runs chat models on Metal. The macOS arm64 wheel includes the engine and compiled shaders. The first generation downloads the selected model. Later runs reuse its weights and the catalogue in `~/.cache/mirai`, including models downloaded there by other applications on Uzu 0.7.12.

Uzu 0.7.12 stores weights in `models/<owner>--<name>`. When it first opens a cache, it deletes `models/mirai`, where Uzu 0.7.10 and earlier kept theirs, and downloads the selected model again. Applications still on an earlier Uzu lose their weights if they share the cache. Set `cache_dir` to keep the two apart.

## Python

Install the macOS arm64 wheel into your RoomKit environment. From a checkout with the wheel in `dist/`, run:

```sh
python -m pip install dist/roomkit_providers-*-macosx_*_arm64.whl
python ../roomkit-examples/python/models/providers/uzu_chat.py --model trymirai/Qwen4-35B-A3B-M "Why is the sky blue?"
```

The Qwen4 checkpoint is about 32 GB. Omit `--model` to use the smaller default, `trymirai/Qwen3.5-0.8B-M`. To use Qwen4 in a channel, pass its catalogue ID to `UzuConfig`.

```python
from roomkit import AIChannel
from roomkit_providers.llm.uzu import Uzu, UzuConfig

provider = Uzu(UzuConfig(model="trymirai/Qwen4-35B-A3B-M"))
channel = AIChannel("assistant", provider=provider)
```

`Uzu.available_models()` offers a short Qwen selection offline. `await provider.list_models()` queries Uzu's catalogue for compatible local chat models without downloading weights. A provider keeps the catalogue it loaded; create another to read a newer one. Set `cache_dir` to choose another storage directory. The first download requires internet access. Cached models can answer offline. On models with switchable reasoning, the default reserves the output budget for the visible answer. Set `enable_thinking=True` on a request to enable reasoning.

### Install a model explicitly

RoomKit downloads the weights on first use and reuses them offline by default.
To manage installations explicitly, set `download_missing=False`. The example below
uses the default model and installs only the revision returned by the registry.

```python
from roomkit_providers.llm.uzu import Uzu, UzuConfig

async def install_default_model():
    config = UzuConfig(download_missing=False, persist_kv_cache=False)
    provider = Uzu(config)
    try:
        models = await provider.managed_models()
        model = next(m for m in models if m.id == config.model)
        if not model.installed:
            await provider.install_model(model.id, model.revision, progress=print)
        return await provider.prepare_model()
    finally:
        await provider.close()
```

Progress reports received and total bytes. The total can be zero until the file list
arrives. Cancel the installation task to pause it and call `install_model` again
to resume. After closing any sessions using the model, use
`await provider.remove_model(model.id, model.revision)` on an open provider
to remove its files. A changed revision requires a fresh catalogue lookup.

### Session reuse

A loaded provider keeps one idle native chat session. A request in the same room
can reuse its processed tokens when the new transcript extends that session's
history. Incoming instructions, tools, and visible messages are checked before
reuse. As in Uzu's native chat server, the caller can omit the same assistant's
previous reasoning when echoing its reply. Callers without a RoomKit room
snapshot can supply a stable, conversation-specific `metadata["uzu_session_id"]`.
Concurrent generations get independent sessions.

For requests with a room ID, completed turns also save a private checkpoint on disk.
A new process can reuse it when the model and the request history match.
By default checkpoints live in `uzu-checkpoints/` under the Mirai cache.
Set `checkpoint_dir` to give an application its own directory, or set
`persist_kv_cache=False` in Python (`false` in Rust) to use only the in-memory
cache. The provider then skips both disk reads and writes. Existing files can
be used again if persistence is re-enabled. Model weights use `cache_dir`
independently.

The native dependency is pinned to the
[RoomKit checkpoint branch of Uzu](https://github.com/sboily/uzu/tree/feat/persistent-kv-cache)
on both Metal and Vulkan.

### Image inputs

The catalogue reports image support per checkpoint in `ModelInfo.supports_vision`. Qwen4-35B-A3B-M accepts image attachments and images returned by tools. Supply an `AIImagePart` with an inline base64 data URL, such as `data:image/png;base64,…`. The local engine reads the decoded bytes.

### Tools and reasoning

Pass standard RoomKit tools and their handler to `AIChannel`. The provider sends their parameter schemas to Uzu. RoomKit receives typed arguments and call IDs, executes the tools through its usual handlers, and sends their results back to the model.

```python
from roomkit.providers.ai import AITool

lookup = AITool(
    name="lookup_ticket",
    description="Look up a ticket code by seat number.",
    parameters={
        "type": "object",
        "properties": {"seat": {"type": "integer"}},
        "required": ["seat"],
    },
)

async def lookup_ticket(name, arguments):
    return {7: "CORAL-719"}.get(arguments["seat"], "Seat unknown")

channel = AIChannel(
    "tickets", provider=provider, tools=[lookup], tool_handler=lookup_ticket,
)
```

`await provider.list_models()` reports tool calling, multiple calls per turn, reasoning and its supported levels in `ModelInfo.capabilities`. The catalogue also reports the architectural context window when the model is downloaded.

Set `enable_thinking` or `reasoning_effort` on the channel or on an individual `AIContext`. Qwen3.5-0.8B offers an on/off switch. A positive effort such as `high` enables its native reasoning. Models with adjustable effort accept their advertised levels, such as `low`, `medium` or `xhigh`. The provider rejects an unavailable level on a model with graded effort. A positive `thinking_budget` enables reasoning. Uzu exposes one shared token limit for reasoning and visible output, controlled by `max_tokens`.

### Generation settings

Set `UzuConfig(context_window=1048576)` to request the full Qwen4-35B-A3B-M context. With the option omitted, Uzu uses its native recommendation. If the requested window exceeds the bundled speculative decoder’s capacity, the provider uses the main model alone for that configuration. This can reduce generation speed. The installed checkpoint is shared by both configurations.

A request with `response_schema` uses Uzu's JSON Schema grammar and RoomKit's output validation. Use a separate turn for a constrained JSON answer after executing tools. For repeatable sampling, set a seed and the native sampling options on the request.

```python
from roomkit.providers.ai import AIContext, AIMessage

context = AIContext(
    messages=[AIMessage(role="user", content="Name a planet.")],
    temperature=0.7,
    max_tokens=64,
    metadata={"uzu_sampling": {"top_k": 20, "top_p": 0.9, "seed": 42}},
)
answer = await provider.generate(context)
```

`uzu_sampling` also accepts `min_p` and `repetition_penalty`. The repetition penalty uses the last 64 tokens by default, configurable with `suffix_repetition_length`. A temperature of zero selects greedy decoding. For streaming, `generate_structured_stream` exposes reasoning fragments, visible text, complete tool calls and final usage counters.

On Qwen4, a RoomKit channel can opt in with `capability_prompt` to keep a conversation warm when its skill instructions or available functions change. The provider appends the new instructions or native tool declarations at the next matching turn, including after restoring a disk checkpoint. Changes to the immutable instructions, reading channel or already-recorded conversation require a fresh prefill. Other model templates receive the complete canonical prompt.

## Rust

Use the `roomkit-providers-uzu` crate with RoomKit's `AiProvider` trait.

```rust
use roomkit_ai::{AiContext, AiMessage, AiProvider, AiRole, ProviderError};
use roomkit_providers_uzu::{Uzu, UzuConfig};

async fn ask() -> Result<String, ProviderError> {
    let provider = Uzu::new(UzuConfig::default())?;
    let request = AiContext {
        messages: vec![AiMessage::new(AiRole::User, "What is two plus two?")],
        ..Default::default()
    };
    let answer = provider.generate(&request).await?;
    provider.close().await;
    Ok(answer.content)
}
```

Use a Tokio runtime. Building Uzu from source on the Mac requires Rust 1.98 or later and Xcode 27 or later with the Metal toolchain. Applications using the prebuilt wheel only need the system frameworks.

### Temporary dependency patch

Cargo applies patches from the application workspace root. If you use Uzu
from another Rust workspace, copy [the patched parser](../../vendor/eventsource-stream/PATCH.md)
to `vendor/eventsource-stream` in that workspace and add this entry to
the root `Cargo.toml` until a fixed release is available.

```toml
[patch.crates-io]
eventsource-stream = { path = "vendor/eventsource-stream" }
```

Check that `cargo tree -i eventsource-stream` lists the local path.
The Python build applies this patch automatically.

### Linux with Vulkan

Uzu 0.7.12 offers an experimental Vulkan backend. Install a Vulkan 1.3 driver. Building the engine requires ALSA development headers (`libasound2-dev` on Ubuntu). Building its shaders requires libclang and either the Vulkan SDK (`VULKAN_SDK`) or Slang 2026.17 or later (`SLANG_DIR`). Add the `vulkan` feature to your Rust dependency, or build from this workspace:

```sh
cargo build --locked --release -p roomkit-providers-uzu --features vulkan
```

For Python, build the wheel from the repository root with `maturin build --locked --release --features uzu-vulkan`. Standard Linux builds omit the embedded engine. Uzu 0.7.12 adds the Vulkan kernels for mixture-of-experts models and sparse attention. This provider has not been tested with Qwen4-35B-A3B-M on Vulkan; dense checkpoints are the safer choice there. See the [upstream Vulkan prerequisites](https://github.com/trymirai/uzu/blob/0.7.12/README.md#development).
