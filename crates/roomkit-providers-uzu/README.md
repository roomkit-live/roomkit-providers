# Local chat with Uzu

On an Apple Silicon Mac running macOS 26.4 or later, the RoomKit provider embeds Uzu and runs chat models on Metal. The macOS arm64 wheel includes the engine and compiled shaders. The first generation downloads the selected model. Later runs reuse its weights and the catalogue in `~/.cache/mirai`, including compatible models previously downloaded by Uzu.

## Python

Install the macOS arm64 wheel into your RoomKit environment. From a checkout with the wheel in `dist/`, run:

```sh
python -m pip install dist/roomkit_providers-*-macosx_*_arm64.whl
python examples/uzu_chat.py --model trymirai/Qwen3.5-0.8B-M "Why is the sky blue?"
```

Pass the provider to a channel as usual.

```python
from roomkit import AIChannel
from roomkit_providers.llm.uzu import Uzu, UzuConfig

provider = Uzu(UzuConfig(model="trymirai/Qwen3.5-0.8B-M"))
channel = AIChannel("assistant", provider=provider)
```

`Uzu.available_models()` offers a short Qwen selection offline. `await provider.list_models()` queries Uzu's catalogue for compatible local chat models without downloading weights. Set `cache_dir` to choose another storage directory. The first download requires internet access. Cached models can answer offline. On models with switchable reasoning, the default reserves the output budget for the visible answer. Set `enable_thinking=True` on a request to enable reasoning.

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

Use a Tokio runtime. Building Uzu from source on the Mac requires Rust 1.98 or later and Xcode with the Metal toolchain. Applications using the prebuilt wheel only need the system frameworks. This provider handles text conversations, streamed text and reasoning, token counts, and per-request sampling temperature and output limits. Tool calls, images and response schemas are unsupported.
