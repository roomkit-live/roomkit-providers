"""ElevenLabs synthesis, streaming text input and per-session request stitching."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

MODEL_MULTILINGUAL_V2 = "eleven_multilingual_v2"
MODEL_TURBO_V2_5 = "eleven_turbo_v2_5"
MODEL_FLASH_V2_5 = "eleven_flash_v2_5"
MODEL_V3 = "eleven_v3"
MODEL_V4 = "eleven_v4"
MODEL_V4_TURBO = "eleven_v4_turbo"
EXPRESSIVE_TAGS = frozenset({"[laughs]", "[whispers]", "[sighs]", "[slow]", "[excited]"})


class ElevenLabsConfig(Config, vendor="elevenlabs", extra="forbid"):
    """Settings for one voice. Enable stream_input for incremental text."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    voice_id: str = Field(default="21m00Tcm4TlvDq8ikWAM", pattern=r"\S")
    model_id: str = Field(default=MODEL_V4_TURBO, pattern=r"\S")
    stability: float = Field(default=0.5, ge=0, le=1)
    similarity_boost: float = Field(default=0.75, ge=0, le=1)
    style: float = Field(default=0, ge=0, le=1)
    use_speaker_boost: bool = True
    output_format: str = "mp3_44100_128"
    optimize_streaming_latency: int | None = Field(default=None, ge=0, le=4)
    expressive: bool = False
    use_context: bool = True
    stream_input: bool = False


class ElevenLabsTTSProvider(Provider[ElevenLabsConfig], config=ElevenLabsConfig):
    """Use HTTP for complete sentences or the selected model's text socket."""
