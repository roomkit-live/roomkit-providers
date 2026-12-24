"""Fish Audio synthesis over HTTP and live MessagePack."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

MODELS = ("drama-3", "s2.1-pro", "s2.1-pro-free", "s2-pro")
SAMPLE_RATES = (8000, 16000, 24000, 32000, 44100)
LATENCIES = ("low", "balanced", "normal")
MAX_DIALOGUE_SPEAKERS = 4


class FishAudioTTSConfig(Config, vendor="fish_audio", urls=("base_url", "ws_url"), extra="forbid"):
    """Specify a known model explicitly to avoid billing at an unexpected rate."""

    api_key: SecretStr = Field(exclude=True, repr=False, min_length=1)
    model: Literal["drama-3", "s2.1-pro", "s2.1-pro-free", "s2-pro"] = "drama-3"
    voice: str | None = None
    expressive: bool = False
    sample_rate: Literal[8000, 16000, 24000, 32000, 44100] = 24000
    latency: Literal["low", "balanced", "normal"] = "balanced"
    speed: float | None = Field(default=None, ge=0.5, le=2.0)
    base_url: str = "https://api.fish.audio"
    ws_url: str = "wss://api.fish.audio/v1/tts/live"
    timeout: float = Field(default=60, gt=0, le=4294967295)
    connect_timeout: float = Field(default=5, gt=0, le=4294967295)


class FishAudioTTSProvider(Provider[FishAudioTTSConfig], config=FishAudioTTSConfig):
    """Synthesize a clip, a cast of up to four or a stream of incoming sentences."""
