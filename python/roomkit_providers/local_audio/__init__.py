"""Local microphone capture and speaker playback with optional PortAudio devices."""

from ._backend import LocalAudioBackend
from ._capture import LocalMicSource

__all__ = ["LocalAudioBackend", "LocalMicSource"]
