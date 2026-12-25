"""Exercise the native MLX Audio worker without a GPU, network or model weights."""

import asyncio
import json
import os
import tempfile
import unittest
import venv
from pathlib import Path

from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers.stt.mlx_audio import MLXAudioSTTProvider

# The isolated worker imports these two modules in a disposable environment.
# The actual subprocess, framed protocol, Rust lock and Python bridge all run.
_ARRAY = """
float32 = float
def zeros(size, dtype):
    return None
class Samples:
    def __init__(self, data, dtype):
        assert dtype == "<i2"
        self.first = int.from_bytes(data[:2], "little", signed=True)
    def astype(self, dtype):
        return self
    def __truediv__(self, scale):
        return self.first / scale
frombuffer = Samples
"""

_RECOGNIZER = """
import os
import time
from types import SimpleNamespace

def load(directory):
    assert os.environ["HF_HUB_OFFLINE"] == "1"
    print("loading model")
    with (directory / "loads").open("a") as log:
        log.write("x")
    if (directory / "legacy").exists():
        def plain_generate(audio, language, sample_rate, max_tokens, transcript_mode):
            return SimpleNamespace(text="sans repères")
        return SimpleNamespace(generate=plain_generate)
    def generate(audio, language, sample_rate, max_tokens, transcript_mode, word_timestamps=False):
        assert sample_rate == 16000
        if audio is None:
            return
        if audio == -1:
            raise ValueError("private model error")
        if audio == 0.5:
            (directory / "started").touch()
            until = time.monotonic() + 5
            while not (directory / "release").exists() and time.monotonic() < until:
                time.sleep(0.01)
        if word_timestamps:
            return SimpleNamespace(text="déjà vu", segments=[
                {"words": [{"word": "déjà", "start": 0, "end": 0.25}]},
                {"words": [{"word": "vu", "start": 0.4, "end": 0.6}]},
            ])
        return SimpleNamespace(text=f" {language} {audio} {transcript_mode} {max_tokens} ")
    return SimpleNamespace(generate=generate)
"""


class MLXAudioTests(unittest.IsolatedAsyncioTestCase):
    @classmethod
    def setUpClass(cls):
        workspace = tempfile.TemporaryDirectory()
        cls.addClassCleanup(workspace.cleanup)
        cls.root = Path(workspace.name)
        venv.EnvBuilder(with_pip=False).create(cls.root)
        cls.python = cls.root / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
        packages = next(cls.root.glob("**/site-packages"))
        (packages / "numpy.py").write_text(_ARRAY)
        (packages / "mlx_audio").mkdir()
        (packages / "mlx_audio" / "stt.py").write_text(_RECOGNIZER)

    def setUp(self):
        self.directory = self.root / self._testMethodName
        self.directory.mkdir()
        (self.directory / "config.json").write_text(json.dumps({"model_type": "cohere_asr_v2"}))
        self.provider = MLXAudioSTTProvider(self.directory, self.python, language="fr-CA")
        self.addAsyncCleanup(self.provider.close)

    async def test_default_worker_accepts_models_without_a_timestamp_parameter(self):
        (self.directory / "legacy").touch()
        await self.provider.warmup()
        result = await self.provider.transcribe(AudioChunk(data=bytes(32000)))
        self.assertEqual(result.text, "sans repères")
        self.assertEqual(result.words, [])

    async def test_optional_word_timestamps_cross_the_native_bridge(self):
        audio = AudioChunk(data=bytes(32000))
        self.assertEqual((await self.provider.transcribe(audio)).words, [])
        timed = MLXAudioSTTProvider(self.directory, self.python, word_timestamps=True)
        self.addAsyncCleanup(timed.close)
        result = await timed.transcribe(audio)
        self.assertEqual(result.text, "déjà vu")
        self.assertEqual(
            result.words,
            [
                {"word": "déjà", "start": 0.0, "end": 0.25},
                {"word": "vu", "start": 0.4, "end": 0.6},
            ],
        )
        self.assertEqual((await timed.transcribe(AudioChunk(data=b""))).words, [])

    async def test_recognizes_each_call_in_its_language_and_closes(self):
        provider = self.provider
        self.assertTrue(provider.supports_language_override)
        self.assertFalse(provider.supports_streaming)
        self.assertTrue(provider.supports_batch_previews)
        self.assertFalse(provider.supports_diarization)
        await provider.warmup()
        result = await provider.transcribe(AudioChunk(data=b"\x00\xe0"), language="en")
        self.assertEqual(result.text, "en -0.25 clean 256")
        self.assertTrue(result.is_final)
        self.assertIsNone(result.language)
        frame = AudioFrame(data=b"\x00\x20")
        self.assertEqual((await provider.transcribe(frame)).text, "fr 0.25 clean 256")
        self.assertEqual((self.directory / "loads").read_text(), "x")
        await provider.close()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            await provider.transcribe(frame)

    async def test_cancelled_preview_reply_cannot_be_used_for_the_final(self):
        preview = asyncio.create_task(self.provider.transcribe(AudioChunk(data=b"\x00\x40")))
        async with asyncio.timeout(10):
            while not (self.directory / "started").exists():
                if preview.done():
                    await preview
                    self.fail("preview returned before release")
                await asyncio.sleep(0.01)
            preview.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await preview
            (self.directory / "release").touch()
            final = await self.provider.transcribe(AudioChunk(data=b"\x00\x00"))
        self.assertEqual(final.text, "fr 0.0 clean 256")
        self.assertEqual((self.directory / "loads").read_text(), "x")

    async def test_a_failed_worker_is_discarded(self):
        with self.assertRaisesRegex(ProviderError, "transcription failed") as error:
            await self.provider.transcribe(AudioChunk(data=b"\x00\x80"))
        self.assertNotIn("private model error", str(error.exception))
        result = await self.provider.transcribe(AudioChunk(data=b"\x00\x00"), language="multi")
        self.assertEqual(result.text, "auto 0.0 clean 256")
        self.assertEqual((self.directory / "loads").read_text(), "xx")

    async def test_timeout_discards_a_stalled_worker_and_preserves_settings(self):
        provider = MLXAudioSTTProvider(
            self.directory,
            self.python,
            transcript_mode="verbatim",
            max_tokens=128,
            timeout_seconds=1,
        )
        self.addAsyncCleanup(provider.close)
        await provider.warmup()
        with self.assertRaisesRegex(ProviderError, "timed out"):
            await provider.transcribe(AudioChunk(data=b"\x00\x40"))
        result = await provider.transcribe(AudioChunk(data=b"\x00\x00"))
        self.assertEqual(result.text, "auto 0.0 verbatim 128")
        self.assertEqual((self.directory / "loads").read_text(), "xx")

    async def test_incompatible_model_is_refused_before_loading(self):
        (self.directory / "config.json").write_text('{"model_type":"other"}')
        with self.assertRaisesRegex(ProviderError, "Cohere"):
            await self.provider.warmup()
        self.assertFalse((self.directory / "loads").exists())
