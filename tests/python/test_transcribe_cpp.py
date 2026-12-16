"""Check the embedded recognizer through the installed RoomKit extension."""

import asyncio
import os
import tempfile
import unittest
import wave
from pathlib import Path

from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers.stt.transcribe_cpp import TranscribeCppSTTProvider


class TranscribeCppTests(unittest.IsolatedAsyncioTestCase):
    async def test_lazy_load_and_close(self):
        provider = TranscribeCppSTTProvider(Path("missing.gguf"), language="fr-CA")
        self.addAsyncCleanup(provider.close)
        self.assertTrue(provider.supports_language_override)
        self.assertTrue(provider.supports_batch_previews)
        self.assertFalse(provider.supports_streaming)
        self.assertFalse(provider.supports_diarization)
        result = await provider.transcribe(AudioChunk(data=b""), language="multi")
        self.assertEqual(result.text, "")
        self.assertTrue(result.is_final)
        self.assertIsNone(result.language)
        with self.assertRaisesRegex(ProviderError, "language"):
            await provider.transcribe(AudioChunk(data=b""), language="unknown")
        with self.assertRaisesRegex(ProviderError, "PCM16"):
            await provider.transcribe(AudioFrame(data=bytes(638)))
        await provider.close()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            await provider.warmup()

    async def test_corrupt_model_errors_are_redacted_and_retryable(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "private-file.gguf"
            path.write_bytes(b"invalid")
            provider = TranscribeCppSTTProvider(path, backend="cpu", transcript_mode="verbatim")
            self.addAsyncCleanup(provider.close)
            for call in (provider.warmup(), provider.transcribe(AudioFrame(data=b"\x01" * 640))):
                with self.assertRaisesRegex(ProviderError, "GGUF") as error:
                    await call
                self.assertNotIn(path.name, str(error.exception))

    def test_configuration(self):
        for settings in ({"backend": "other"}, {"transcript_mode": "other"}):
            with self.assertRaises(ValueError):
                TranscribeCppSTTProvider("model.gguf", **settings)
        with self.assertRaisesRegex(RuntimeError, "language"):
            TranscribeCppSTTProvider("model.gguf", language="unknown")

    @unittest.skipUnless(
        os.getenv("STT_MODEL") and os.getenv("STT_WAV"),
        "requires a local Cohere GGUF and a 16 kHz mono PCM16 speech WAV",
    )
    async def test_local_speech(self):
        provider = TranscribeCppSTTProvider(
            os.environ["STT_MODEL"], backend=os.getenv("STT_BACKEND", "auto")
        )
        self.addAsyncCleanup(provider.close)
        with wave.open(os.environ["STT_WAV"]) as source:
            self.assertEqual(
                (source.getframerate(), source.getnchannels(), source.getsampwidth()), (16000, 1, 2)
            )
            pcm = source.readframes(source.getnframes())
        await provider.warmup()
        silence = await provider.transcribe(AudioChunk(data=bytes(32_000)), language="en")
        self.assertEqual(silence.text, "")
        a, b = await asyncio.gather(
            provider.transcribe(AudioChunk(data=pcm)),
            provider.transcribe(AudioFrame(data=pcm), language="multi"),
        )
        self.assertTrue(a.text.strip())
        self.assertEqual(a.text, b.text)
        self.assertTrue(a.is_final and b.is_final)
