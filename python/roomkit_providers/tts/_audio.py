"""Mono PCM helpers for the optional Python speech engines."""

import base64
import io
import wave
from collections.abc import AsyncIterator
from typing import Any

from roomkit.models import AudioContent
from roomkit.voice import AudioChunk


def numpy_to_pcm_s16le(samples: Any) -> bytes:
    import numpy as np

    return (np.clip(samples, -1.0, 1.0) * 32767).astype("<i2").tobytes()


def wrap_wav(pcm: bytes, sample_rate: int) -> bytes:
    output = io.BytesIO()
    with wave.open(output, "wb") as wav:
        wav.setparams((1, 2, sample_rate, 0, "NONE", "not compressed"))
        wav.writeframes(pcm)
    return output.getvalue()


async def collect_wav_content(
    chunks: AsyncIterator[AudioChunk], *, text: str, sample_rate: int
) -> AudioContent:
    pcm = b"".join([chunk.data async for chunk in chunks])
    encoded = base64.b64encode(wrap_wav(pcm, sample_rate)).decode("ascii")
    return AudioContent(
        url=f"data:audio/wav;base64,{encoded}",
        mime_type="audio/wav",
        transcript=text,
        duration_seconds=len(pcm) / 2 / sample_rate,
    )
