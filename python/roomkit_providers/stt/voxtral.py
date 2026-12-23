"""Mistral Voxtral file and realtime speech recognition."""

from base64 import b64encode
from typing import ClassVar, Self
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit

from pydantic import (
    BaseModel,
    Field,
    SecretStr,
    StrictBytes,
    field_serializer,
    field_validator,
    model_validator,
)
from roomkit.voice import speaker_label

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["VoxtralSTTConfig", "VoxtralSTTProvider", "VoxtralTurnDetection"]


class VoxtralTurnDetection(BaseModel, extra="forbid", frozen=True):
    """Thresholds for the realtime model's own turn detector."""

    start_threshold: float = 0.5
    eager_end_threshold: float = 0.5
    end_threshold: float = 0.33
    min_silence_ms: int = Field(default=500, ge=0, le=2**32 - 1)
    end_timeout_ms: int = Field(default=3000, ge=0, le=2**32 - 1)

    @model_validator(mode="after")
    def _thresholds(self) -> Self:
        if not 0 <= self.end_threshold < self.eager_end_threshold <= self.start_threshold <= 1:
            raise ValueError(
                "expected 0 <= end_threshold < eager_end_threshold <= start_threshold <= 1"
            )
        if self.end_timeout_ms < self.min_silence_ms:
            raise ValueError("end_timeout_ms must be at least min_silence_ms")
        return self

    @classmethod
    def aggressive(cls) -> Self:
        """Use the shorter pause preset."""
        return cls(eager_end_threshold=0.4, min_silence_ms=300, end_timeout_ms=2500)


class VoxtralSTTConfig(Config, vendor="voxtral", urls=("realtime_url",), extra="forbid"):
    """Choose file and realtime models independently. Use turn_detection=None for diarization."""

    _service_name: ClassVar[str] = "VoxtralSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = Field(default="voxtral-mini-transcribe-3-1", min_length=1)
    realtime_model: str = Field(default="voxtral-mini-transcribe-realtime-3-1", min_length=1)
    language: str | None = None
    languages: list[str] = Field(default_factory=list)
    context_bias: list[str] = Field(default_factory=list, repr=False)
    streaming_delay_ms: int = 480
    turn_detection: VoxtralTurnDetection | None = Field(default_factory=VoxtralTurnDetection)
    final_wait_ms: int | None = Field(default=None, ge=0, le=2**32 - 1)
    diarize: bool = False
    speaker_references: dict[str, StrictBytes] = Field(
        default_factory=dict, repr=False, max_length=8
    )
    diarized_pause_ms: int = Field(default=1500, ge=1, le=2**32 - 1)
    base_url: str = "https://api.mistral.ai"
    realtime_url: str | None = None
    timeout: float = Field(default=60.0, ge=1e-9, le=2**32 - 1)
    connect_timeout: float = Field(default=5.0, ge=1e-9, le=2**32 - 1)
    handshake_timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)
    final_timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        value = key.get_secret_value()
        if not value or not value.isascii() or not value.isprintable() or " " in value:
            raise ValueError("api_key must contain only visible ASCII characters")
        return key

    @field_validator("speaker_references")
    @classmethod
    def _named_clips(cls, clips: dict[str, bytes]) -> dict[str, bytes]:
        for name, clip in clips.items():
            label = speaker_label(name, unattributed=("unknown", "UU", "PENDING"))
            if not clip or name != label or name.isnumeric() or name.lower() == "speaker":
                raise ValueError("speaker_references need distinct names and nonempty clips")
        return clips

    @field_serializer("speaker_references", when_used="json")
    def _encode(self, clips: dict[str, bytes]) -> dict[str, str]:
        return {name: b64encode(data).decode("ascii") for name, data in clips.items()}

    @model_validator(mode="after")
    def _validate_session(self) -> Self:
        def code_of(language: str) -> str:
            code = language.strip().lower().replace("_", "-").split("-")[0]
            if code != "yue" and not (len(code) == 2 and code.isascii() and code.isalpha()):
                raise ValueError("expected an ISO 639-1 language code or yue")
            return code

        if self.diarize and self.turn_detection is not None:
            raise ValueError("set turn_detection=None with diarize=True")
        if self.speaker_references and not self.diarize:
            raise ValueError("speaker_references require diarize=True")
        if self.languages and (self.language is not None or not 2 <= len(self.languages) <= 5):
            raise ValueError("choose one language or two to five candidate languages")
        if self.language is not None:
            code_of(self.language)
        candidates = {code_of(language) for language in self.languages}
        if len(candidates) != len(self.languages) or candidates & {"hi", "ur", "pa", "mr", "gu"}:
            raise ValueError("invalid Voxtral candidate languages")
        delay = self.streaming_delay_ms
        if delay != 2400 and not 80 <= delay <= 1200:
            raise ValueError("streaming_delay_ms must be 80 through 1200, or 2400")
        if self.realtime_model == "voxtral-mini-transcribe-realtime-3-1" and delay % 80:
            raise ValueError("streaming_delay_ms must be a multiple of 80 through 1200, or 2400")
        return self

    @property
    def final_wait_s(self) -> float:
        """Fallback wait after turn.end, in seconds."""
        if self.final_wait_ms is not None:
            return self.final_wait_ms / 1000
        return (self.streaming_delay_ms + 100) / 1000

    @property
    def next_turn_wait_s(self) -> float:
        """Maximum fallback wait when the next turn has already begun."""
        return min(self.final_wait_s, 0.95 * self.streaming_delay_ms / 1000)

    @property
    def stream_url(self) -> str:
        """Inspect the WebSocket URL, including its model query."""
        url = self.realtime_url or self.base_url.rstrip("/") + "/v1/audio/transcriptions/realtime"
        parts = urlsplit(url)
        scheme = {"https": "wss", "http": "ws"}.get(parts.scheme, parts.scheme)
        query = urlencode(
            [*parse_qsl(parts.query, keep_blank_values=True), ("model", self.realtime_model)]
        )
        return urlunsplit((scheme, parts.netloc, parts.path, query, ""))


class VoxtralSTTProvider(StreamingProvider[VoxtralSTTConfig], config=VoxtralSTTConfig):
    """Transcribe recordings and live streams, optionally identifying speakers."""
