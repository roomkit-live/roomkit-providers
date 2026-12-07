"""Exercise the optional local STT adapter without loading model weights."""

import unittest
from unittest.mock import AsyncMock, MagicMock, patch

from roomkit.voice.audio_frame import AudioFrame
from roomkit.voice.base import AudioChunk
from roomkit_providers import _native
from roomkit_providers.stt.parakeet import ParakeetMultitalkerSTTProvider


class ParakeetTests(unittest.IsolatedAsyncioTestCase):
    async def test_independent_sessions_keep_overlapping_speaker_segments(self):
        first, second = MagicMock(), MagicMock()
        first.transcribe = AsyncMock(
            return_value=("hello hi", [("A", "hello", 0, 60), ("B", "hi", 20, 80)])
        )
        second.transcribe = AsyncMock(return_value=("again", [("A", "again", None, None)]))
        with patch.object(_native, "ParakeetRecognizer", create=True) as constructor:
            constructor.return_value.open_session.side_effect = [first, second]
            provider = ParakeetMultitalkerSTTProvider("models", "sortformer.onnx")
            one, two = provider.open_diarization_session(), provider.open_diarization_session()
            result = await one.transcribe(AudioFrame(data=b"\x01\x00"))
            first.transcribe.assert_awaited_once_with(b"\x01\x00", 16000, 1, "pcm_s16le")
            self.assertEqual(
                [(s.speaker, s.start_ms, s.end_ms) for s in result.segments],
                [("A", 0, 60), ("B", 20, 80)],
            )
            self.assertEqual((await two.transcribe(AudioChunk(data=b"\x00\x00"))).text, "again")
            await provider.close()
            with self.assertRaisesRegex(RuntimeError, "closed"):
                provider.open_diarization_session()

    async def test_build_without_the_optional_feature(self):
        with patch.object(_native, "ParakeetRecognizer", None, create=True):
            with self.assertRaisesRegex(RuntimeError, "parakeet feature"):
                ParakeetMultitalkerSTTProvider("models", "sortformer.onnx")
