"""Qwen Audio recognition of live audio and recordings on QwenCloud."""

from typing import Annotated, ClassVar, Literal, Self

from pydantic import Field, SecretStr, StringConstraints, field_validator, model_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["QwenAudioSTTConfig", "QwenAudioSTTProvider"]


class QwenAudioSTTConfig(Config, vendor="qwen_audio", extra="forbid"):
    """Recognize speech in the region of the API key.

    ``model`` transcribes recordings of up to five minutes and
    ``streaming_model`` follows a microphone. The service sends no partial
    text for some languages, French among them: a stream then only returns
    each sentence once it is final. A stream names its language only when each
    of ``language_hints``, or the language of the call, is ``en``, ``es``,
    ``ja``, ``ko``, ``pt`` or ``zh``. ``diarize`` labels the speakers of a
    recording; in a stream the service has to enable it for the account.
    """

    _service_name: ClassVar[str] = "QwenAudioSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    region: str = Field(default="ap-southeast-1", pattern=r"^[a-z0-9-]+$")
    base_url: str | None = None
    model: str = Field(default="qwen-audio-4-asr", pattern=r"\S")
    streaming_model: str = Field(default="qwen-audio-4-asr-streaming", pattern=r"\S")
    language_hints: list[str] = Field(default_factory=list)
    vocabulary: dict[
        Annotated[str, StringConstraints(pattern=r"\S")], Literal[1, 2, 3, 4, 5, 50]
    ] = Field(default_factory=dict, max_length=2000, repr=False)
    context: str | None = Field(default=None, pattern=r"\S", max_length=400, repr=False)
    near_field: bool = False
    max_sentence_silence_ms: int = Field(default=800, ge=200, le=6000)
    interim_results: bool = True
    speech_noise_threshold: float | None = Field(default=None, ge=-1, le=1)
    remove_disfluencies: bool = False
    diarize: bool = False
    timeout_s: float = Field(default=60.0, ge=1e-9, le=4294967295)
    connect_timeout_s: float = Field(default=10.0, ge=1e-9, le=4294967295)

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        value = key.get_secret_value()
        if not value or not value.isascii() or not value.isprintable() or " " in value:
            raise ValueError("api_key must contain only visible ASCII characters")
        return key

    @field_validator("vocabulary")
    @classmethod
    def _strongest(cls, terms: dict[str, int]) -> dict[str, int]:
        if sum(weight == 50 for weight in terms.values()) > 50:
            raise ValueError("at most 50 terms can have the weight 50")
        return terms

    @model_validator(mode="after")
    def _speakers(self) -> Self:
        if self.diarize and self.remove_disfluencies:
            raise ValueError("diarize and remove_disfluencies are exclusive")
        return self


class QwenAudioSTTProvider(StreamingProvider[QwenAudioSTTConfig], config=QwenAudioSTTConfig):
    """Follow a microphone turn after turn and transcribe recordings."""
