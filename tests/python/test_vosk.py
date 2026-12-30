"""Check the embedded recognizer over a small library with Vosk's C interface."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import wave
from importlib.metadata import PackageNotFoundError
from pathlib import Path
from unittest.mock import patch

from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk
from roomkit_providers import _speech_runtime
from roomkit_providers.stt.vosk import VoskSTTProvider

SOURCE = Path(__file__).resolve().parents[2] / "crates/roomkit-providers-vosk/tests/fake_vosk.c"


def sound(*script: int) -> AudioChunk:
    """A tenth of a second for each: a word, or 0 for a silence."""
    return AudioChunk(data=b"".join(bytes([said]) * 3200 for said in script))


class InstallationTests(unittest.TestCase):
    def test_the_library_comes_from_the_installed_package_alone(self):
        with patch.object(_speech_runtime, "distribution", side_effect=PackageNotFoundError):
            with self.assertRaisesRegex(ImportError, r"roomkit-providers\[vosk\]"):
                VoskSTTProvider("model")
        with patch.object(_speech_runtime, "distribution") as package:
            package.return_value.locate_file.return_value = "absent/libvosk.so"
            with self.assertRaisesRegex(ImportError, "missing libvosk.so"):
                VoskSTTProvider("model")


@unittest.skipUnless(
    sys.platform != "win32" and shutil.which("cc") and SOURCE.is_file(),
    "requires a C compiler and the repository",
)
class RecognitionTests(unittest.IsolatedAsyncioTestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.model = Path(folder.name) / "model"
        (cls.model / "am").mkdir(parents=True)
        library = Path(folder.name) / "libvosk.so"
        subprocess.run(["cc", "-shared", "-fPIC", "-o", library, SOURCE], check=True)
        package = patch.object(_speech_runtime, "distribution")
        package.start().return_value.locate_file.return_value = library
        cls.addClassCleanup(package.stop)

    def open(self, **settings) -> VoskSTTProvider:
        provider = VoskSTTProvider(self.model, **settings)
        self.addAsyncCleanup(provider.close)
        return provider

    async def test_a_stream_gives_previews_then_each_phrase(self):
        provider = self.open(phrases=["oui", "Je confirme"], min_confidence=0.9)
        self.assertTrue(provider.supports_streaming and provider.supports_speech_end)
        self.assertTrue(provider.keeps_stream_across_turns)
        self.assertFalse(provider.supports_language_override)

        async def microphone():
            # An unknown sound, "oui", then a phrase that is not sure enough.
            yield sound(4, 0, 1, 0)
            yield sound(2, 3, 0)

        results = [
            (result.text, result.is_final, result.is_speech_end)
            async for result in provider.transcribe_stream(microphone())
        ]
        self.assertEqual(
            results,
            [
                ("oui", False, False),
                ("oui", True, True),
                ("je", False, False),
                ("je confirme", False, False),
                ("", True, True),
            ],
        )

    async def test_a_passage_has_its_words_and_confidence(self):
        result = await self.open().transcribe(sound(1, 0, 2, 3))
        self.assertEqual((result.text, result.confidence), ("oui je confirme", 0.6))
        self.assertEqual([word["word"] for word in result.words], ["oui", "je", "confirme"])

    async def test_failures(self):
        with self.assertRaisesRegex(ProviderError, "peut-être"):
            await self.open(phrases=["oui", "peut-être"]).warmup()
        with self.assertRaisesRegex(ProviderError, "PCM16"):
            await self.open().transcribe(AudioChunk(data=bytes(640), channels=2))
        with self.assertRaises(TypeError):
            VoskSTTProvider(self.model, phrases="oui")
        for settings in ({"phrases": [""]}, {"min_confidence": 2}):
            with self.assertRaisesRegex(RuntimeError, "invalid Vosk setting"):
                VoskSTTProvider(self.model, **settings)


@unittest.skipUnless(
    os.getenv("VOSK_MODEL_DIR") and os.getenv("VOSK_WAV"),
    'requires Vosk, a small French model and a WAV that says "Je confirme"',
)
class LocalSpeechTests(unittest.IsolatedAsyncioTestCase):
    async def test_local_speech(self):
        with wave.open(os.environ["VOSK_WAV"]) as source:
            audio = AudioChunk(data=source.readframes(source.getnframes()) + bytes(32_000))
        for phrases, heard in (["oui", "Je confirme"], "je confirme"), (["oui", "non"], ""):
            provider = VoskSTTProvider(
                os.environ["VOSK_MODEL_DIR"], phrases=phrases, min_confidence=0.9
            )
            self.addAsyncCleanup(provider.close)
            self.assertEqual((await provider.transcribe(audio)).text, heard)
