"""Exercise the optional local STT adapter without loading model weights."""

import json
import unittest
from unittest.mock import AsyncMock, MagicMock, patch

from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers import _native
from roomkit_providers.stt.parakeet import ParakeetMultitalkerSTTProvider


class ParakeetTests(unittest.IsolatedAsyncioTestCase):
    async def test_independent_sessions_keep_overlapping_speaker_segments(self):
        first, second = MagicMock(), MagicMock()
        first.transcribe_frame = AsyncMock(
            return_value=json.dumps(
                {
                    "text": "hello hi",
                    "segments": [["A", "hello", 0, 60], ["B", "hi", 20, 80]],
                    "language": "en",
                    "confidence": 0.875,
                    "words": [{"word": "hello", "speaker": "A"}],
                }
            )
        )
        second.transcribe = AsyncMock(
            return_value=json.dumps({"text": "again", "segments": [["A", "again", None, None]]})
        )
        with patch.object(_native, "SttRecognizer") as constructor:
            constructor.return_value.capabilities.return_value = (True, True, False, False)
            constructor.return_value.close = AsyncMock()
            constructor.return_value.open_session.side_effect = [first, second]
            provider = ParakeetMultitalkerSTTProvider("models", "sortformer.onnx")
            self.assertTrue(provider.supports_segmented_diarization)
            self.assertFalse(provider.supports_batch_previews)
            self.assertTrue(provider.supports_diarization)
            constructor.assert_called_once_with(
                "parakeet", '{"model_dir":"models","diarizer_path":"sortformer.onnx"}'
            )
            one, two = provider.open_diarization_session(), provider.open_diarization_session()
            result = await one.transcribe(AudioFrame(data=b"\x01\x00"), language="fr")
            first.transcribe_frame.assert_awaited_once_with(b"\x01\x00", 16000, 1, 2, "fr")
            self.assertEqual(result.language, "en")
            self.assertEqual(result.confidence, 0.875)
            self.assertEqual(result.words, [{"word": "hello", "speaker": "A"}])
            self.assertEqual(
                [(s.speaker, s.start_ms, s.end_ms) for s in result.segments],
                [("A", 0, 60), ("B", 20, 80)],
            )
            self.assertEqual((await two.transcribe(AudioChunk(data=b"\x00\x00"))).text, "again")
            await provider.close()
            constructor.return_value.close.assert_awaited_once()
            with self.assertRaisesRegex(RuntimeError, "closed"):
                provider.open_diarization_session()

    async def test_build_without_the_optional_feature(self):
        with (
            patch.object(_native, "SttRecognizer") as recognizer,
            patch("roomkit_providers._process.start") as start,
        ):
            recognizer.require.side_effect = RuntimeError("parakeet feature disabled")
            with self.assertRaisesRegex(RuntimeError, "parakeet feature"):
                ParakeetMultitalkerSTTProvider("models", "sortformer.onnx")
            start.assert_not_called()
            recognizer.assert_not_called()
