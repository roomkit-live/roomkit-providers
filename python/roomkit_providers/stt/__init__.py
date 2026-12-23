"""Speech recognizers for RoomKit."""

from roomkit.providers.ai import ProviderError

__all__ = ["STTError"]


class STTError(ProviderError):
    """A speech recognition failure, with the service or WebSocket code when available."""

    def __init__(
        self,
        message: str,
        *,
        provider: str = "STT",
        code: str | None = None,
        error_type: str | None = None,
        request_id: str | None = None,
        retryable: bool = False,
        status_code: int | None = None,
    ) -> None:
        super().__init__(message, retryable=retryable, provider=provider, status_code=status_code)
        self.code = code
        self.error_type = error_type
        self.request_id = request_id
