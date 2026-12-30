"""Check the embedded recognizer and wake detector through the native module."""

import asyncio
import os
import tempfile
import unittest
import wave
from pathlib import Path
from unittest import mock

from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk, AudioFrame, WakeWordDetector
from roomkit_providers.local_models import MODELS_DIR_ENV, ModelNotDownloadedError
from roomkit_providers.pipeline.wake import TinyAsrWakeWordConfig, TinyAsrWakeWordDetector
from roomkit_providers.stt.tinyasr import TinyAsrSTTProvider


def recording() -> bytes:
    with wave.open(os.environ["TINYASR_WAV"]) as source:
        assert (source.getframerate(), source.getnchannels(), source.getsampwidth()) == (
            16000,
            1,
            2,
        )
        return source.readframes(source.getnframes())


real_speech = unittest.skipUnless(
    os.getenv("TINYASR_MODEL_DIR") and os.getenv("TINYASR_WAV"),
    'requires the TinyASR French pack and a WAV that begins with "Salut Marcel"',
)


class TinyAsrSttTests(unittest.IsolatedAsyncioTestCase):
    async def test_lazy_load_and_close(self):
        provider = TinyAsrSTTProvider(Path("missing.tzf"), language="fr-CA")
        self.addAsyncCleanup(provider.close)
        self.assertTrue(provider.supports_language_override)
        self.assertTrue(provider.supports_batch_previews)
        self.assertFalse(provider.supports_streaming)
        result = await provider.transcribe(AudioChunk(data=bytes(32_000)), language="multi")
        self.assertEqual((result.text, result.is_final), ("", True))
        with self.assertRaisesRegex(ProviderError, "PCM16"):
            await provider.transcribe(AudioFrame(data=bytes(640), channels=2))
        await provider.close()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            await provider.warmup()

    async def test_corrupt_model_errors_are_redacted_and_retryable(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "private-file.tzf"
            path.write_bytes(b"invalid")
            provider = TinyAsrSTTProvider(path)
            self.addAsyncCleanup(provider.close)
            for call in (provider.warmup(), provider.transcribe(AudioFrame(data=b"\x01" * 640))):
                with self.assertRaisesRegex(ProviderError, "TinyASR pack") as error:
                    await call
                self.assertNotIn(path.name, str(error.exception))

    def test_configuration(self):
        for settings in ({"language": "auto"}, {"threads": 0}):
            with self.assertRaises(RuntimeError):
                TinyAsrSTTProvider("fr-de.tzf", **settings)

    @real_speech
    async def test_local_speech(self):
        provider = TinyAsrSTTProvider(Path(os.environ["TINYASR_MODEL_DIR"]) / "fr-de.tzf")
        self.addAsyncCleanup(provider.close)
        audio = AudioChunk(data=recording())
        a, b = await asyncio.gather(
            provider.transcribe(audio), provider.transcribe(audio, language="fr")
        )
        self.assertIn("marcel", a.text.lower())
        self.assertEqual(a.text, b.text)
        with self.assertRaisesRegex(ProviderError, "fr, de"):
            await provider.transcribe(audio, language="ja")


class TinyAsrWakeTests(unittest.TestCase):
    def test_phrases_and_sensitivity_are_checked_before_the_model_is_opened(self):
        for phrases, message in (
            ([], "at least one"),
            (["salut"], "too short"),
            (["ok marcel/2"], "words only"),
            (["salut marcel"], "TinyASR pack"),
        ):
            with self.assertRaisesRegex(ValueError, message):
                TinyAsrWakeWordDetector.french(phrases, directory="missing")
        with self.assertRaises(TypeError):
            TinyAsrWakeWordDetector.french("salut marcel", directory="missing")
        with (
            tempfile.TemporaryDirectory() as empty,
            mock.patch.dict(os.environ, {MODELS_DIR_ENV: empty}),
            self.assertRaisesRegex(ModelNotDownloadedError, "download tinyasr-fr-de"),
        ):
            TinyAsrWakeWordDetector.french(["salut marcel"])
        for settings in ({"max_distance": 1}, {"max_distance": float("nan")}, {"boost": -1}):
            with self.assertRaises(ValueError):
                TinyAsrWakeWordConfig(**settings)
        self.assertEqual(TinyAsrWakeWordDetector.validate_phrase(" salut  marcel "), "salut marcel")

    @real_speech
    def test_a_phrase_is_heard_once_with_the_time_of_its_start(self):
        detector = TinyAsrWakeWordDetector.french(
            ["hey alexa", "salut marcel"], directory=os.environ["TINYASR_MODEL_DIR"]
        )
        self.assertIsInstance(detector, WakeWordDetector)
        audio = bytes(32_000) + recording() + bytes(64_000)
        heard = []
        for start in range(0, len(audio) - 639, 640):
            frame = AudioFrame(data=audio[start : start + 640], sample_rate=16000)
            if found := detector.process(frame, "microphone"):
                heard.append((found.phrase, start / 32 + 20 - found.elapsed_ms))
        ((phrase, start),) = heard
        self.assertEqual(phrase, "salut marcel")
        self.assertTrue(500 < start < 2500, start)
        detector.reset("microphone")
        with self.assertRaisesRegex(ValueError, "PCM16"):
            detector.process(AudioFrame(data=bytes(4), sample_width=1), "microphone")
        detector.close()
        with self.assertRaisesRegex(ValueError, "closed"):
            detector.process(AudioFrame(data=bytes(640)), "microphone")
