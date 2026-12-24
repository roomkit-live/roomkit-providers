"""Exercise the installed library boundary with a silent C test double."""

import asyncio
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path
from unittest.mock import patch

from roomkit.providers.ai import ProviderError
from roomkit_providers.tts.pocket import PocketTTSConfig, PocketTTSProvider
from roomkit_providers.tts.sherpa_onnx import SherpaOnnxTTSConfig, SherpaOnnxTTSProvider


class ConfigTests(unittest.TestCase):
    def test_export_only(self):
        for setting in ("voices", "language", "device", "quantize"):
            with self.assertRaises(ValueError):
                PocketTTSConfig(directory=".", voice="amy", **{setting: "old"})

    def test_speaker_lookup(self):
        cfg = SherpaOnnxTTSConfig(voice_names=("one", "two"), speaker_id=1)
        self.assertEqual(cfg.speaker_id_for(None), 1)
        self.assertEqual(cfg.speaker_id_for("one"), 0)
        self.assertEqual(cfg.speaker_id_for("1"), 1)
        with self.assertRaisesRegex(ValueError, "one, two"):
            cfg.speaker_id_for("unknown")

    def test_only_pinned_runtime(self):
        with patch("roomkit_providers._speech_runtime.distribution") as dist:
            dist.return_value.version = "2.0.3"
            with self.assertRaisesRegex(ImportError, "2.0.4"):
                SherpaOnnxTTSProvider(SherpaOnnxTTSConfig())


@unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("cc"), "Linux C fixture")
class InstalledTests(unittest.IsolatedAsyncioTestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name)
        lib = cls.root / "sherpa.so"
        subprocess.run(
            [
                "cc",
                "-shared",
                "-fPIC",
                "-o",
                str(lib),
                str(Path(__file__).with_name("silent_sherpa.c")),
            ],
            check=True,
        )
        package = patch("roomkit_providers._speech_runtime.distribution")
        dist = package.start()
        cls.addClassCleanup(package.stop)
        dist.return_value.version = "2.0.4"
        dist.return_value.locate_file.return_value = lib
        (cls.root / "graph").write_bytes(b"graph")
        for i, name in enumerate(("one", "two"), 1):
            with wave.open(str(cls.root / name), "wb") as w:
                w.setparams((1, 2, 24000, 0, "NONE", ""))
                w.writeframes(bytes(i * 2))
        keys = "lm_main lm_flow encoder decoder text_conditioner vocab_json token_scores_json"
        (cls.root / "pocket.json").write_text(
            json.dumps(
                dict(
                    language="english",
                    sample_rate=24000,
                    default_temperature=0.7,
                    eos_threshold=-4,
                    voices=dict(one="one", two="two"),
                    files=dict.fromkeys(keys.split(), "graph"),
                )
            )
        )

    def pocket(self):
        provider = PocketTTSProvider(PocketTTSConfig.from_directory(self.root, "one"))
        self.addAsyncCleanup(provider.close)
        return provider

    def sherpa(self):
        graph = str(self.root / "graph")
        provider = SherpaOnnxTTSProvider(
            SherpaOnnxTTSConfig(model=graph, tokens=graph, voice_names=("one", "two"))
        )
        self.addAsyncCleanup(provider.close)
        return provider

    async def check_frames(self, provider, voice, count):
        frames = [f async for f in provider.synthesize_stream("Hello", voice=voice)]
        self.assertEqual([f.is_final for f in frames], [False, True])
        self.assertEqual(frames[0].sample_rate, 24000)
        self.assertEqual(frames[0].data, bytes(2 * count))

    async def test_export_selects_the_requested_reference(self):
        provider = self.pocket()
        self.assertEqual(provider.default_voice, "one")
        await provider.warmup()
        await self.check_frames(provider, None, 1)
        await self.check_frames(provider, "two", 2)
        await provider.close()
        await self.check_frames(provider, None, 1)
        with self.assertRaisesRegex(ProviderError, "unknown Pocket"):
            await anext(provider.synthesize_stream("Hello", voice="bad"))

    async def test_catalog_indices_and_final_only_buffer(self):
        provider = self.sherpa()
        await asyncio.gather(
            self.check_frames(provider, "one", 1), self.check_frames(provider, "two", 2)
        )
        frames = [f async for f in provider.synthesize_stream("First.\n\nSecond.")]
        self.assertEqual([f.is_final for f in frames], [False, False, True])
        result = await provider.synthesize("Hello")
        self.assertTrue(result.url.startswith("data:audio/wav;base64,"))

    async def test_stop_early_and_reuse(self):
        provider = self.sherpa()
        stream = provider.synthesize_stream("Long")
        self.assertTrue((await anext(stream)).data)
        await stream.aclose()
        await asyncio.wait_for(self.check_frames(provider, None, 1), 3)

    async def test_no_audio_and_error(self):
        provider = self.sherpa()
        self.assertEqual([f.data async for f in provider.synthesize_stream(" ")], [b""])
        with self.assertRaisesRegex(ProviderError, "generation failed"):
            await anext(provider.synthesize_stream("Fail"))
