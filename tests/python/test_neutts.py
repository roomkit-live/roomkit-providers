"""Exercise the NeuTTS Mini bridge with a stand-in for Neuphonic's library."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import aclosing
from pathlib import Path

from roomkit.providers.ai import ProviderError
from roomkit.voice import TTSProvider
from roomkit_providers.tts.neutts import NeuTTSConfig, NeuTTSProvider

_ROOT = Path(__file__).resolve().parents[2]
_FAKE = _ROOT / "crates/roomkit-providers-neutts/tests/fake_neutts.c"
_LIBRARY = "libneutts.dylib" if sys.platform == "darwin" else "libneutts.so"


def _install(root: Path) -> None:
    subprocess.run(["cc", "-shared", "-fPIC", "-o", root / _LIBRARY, _FAKE], check=True)
    for folder, voice in (("voices", "camille"), ("own", "louis")):
        (root / folder).mkdir()
        (root / folder / f"{voice}.mtv").touch()
        listed = {voice: {"language": "fr", "transcript": "Hello"}}
        (root / folder / "voices.json").write_text(json.dumps(listed))
    for name in ("backbone", "decoder"):
        (root / f"neutts-{name}-q8_0.gguf").touch()


class NeuTTSTests(unittest.IsolatedAsyncioTestCase):
    def test_rejects_unsupported_options_before_opening_files(self):
        with self.assertRaises(TypeError):
            NeuTTSProvider(object())
        for options in ({"language": "ru"}, {"threads": 0}, {"seed": -1}, {"neural_engine": "on"}):
            with self.assertRaises(ValueError):
                NeuTTSProvider(NeuTTSConfig(**options))

    def test_mini_rejects_legacy_nano_and_air_options(self):
        for key, value in {
            "backbone_repo": "legacy-model",
            "codec_repo": "legacy-codec",
            "device": "cuda",
            "streaming_pre_buffer": 2,
            "voices": {"name": {"ref_audio": "voice.wav", "ref_text": "private"}},
        }.items():
            with self.subTest(key=key):
                with self.assertRaisesRegex(ValueError, key) as error:
                    NeuTTSConfig(**{key: value})
                self.assertNotIn("private", str(error.exception))

    async def test_missing_library_is_reported_but_silence_needs_none(self):
        tts = NeuTTSProvider(NeuTTSConfig(language="fr"))
        self.assertIsInstance(tts, TTSProvider)
        self.assertEqual(tts.name, "NeuTTS")
        self.assertIsNone(tts.default_voice)
        self.assertTrue(tts.supports_sentence_synthesis)
        frames = [frame async for frame in tts.synthesize_stream("…")]
        self.assertEqual([frame.is_final for frame in frames], [True])
        with self.assertRaisesRegex(ProviderError, "installed neutts package"):
            await tts.warmup()
        await tts.close()

    @unittest.skipUnless(_FAKE.is_file() and shutil.which("cc"), "needs a checkout and cc")
    async def test_options_voices_and_audio_cross_the_bridge(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            _install(root)
            tts = NeuTTSProvider(
                NeuTTSConfig(
                    library=folder,
                    model=folder,
                    language="fr-CA",
                    voices=str(root / "own"),
                    neural_engine="off",
                    threads=3,
                    seed=0xFEDCBA9876543210,
                )
            )
            voices = await tts.list_voices(language="fr")
            self.assertEqual([voice.id for voice in voices], ["camille", "louis"])
            for voice, level in ((None, 16383), ("louis", -16383)):
                frames = [f async for f in tts.synthesize_stream("Yes.", voice=voice)]
                self.assertEqual([f.is_final for f in frames], [False] * 4 + [True])
                self.assertEqual((frames[0].sample_rate, len(frames[0].data)), (24000, 480))
                sample = int.from_bytes(frames[0].data[:2], "little", signed=True)
                self.assertEqual(sample, level)
            async with aclosing(tts.synthesize_stream("An endless text")) as endless:
                self.assertTrue((await anext(endless)).data)
            # The interrupted synthesis has given the model back.
            clip = await tts.synthesize("Yes.")
            self.assertEqual(clip.duration_seconds, 0.04)
            with self.assertRaisesRegex(ProviderError, "refused: refuse the café"):
                await tts.synthesize("refuse the café")
            await tts.close()

    @unittest.skipUnless(os.getenv("NEUTTS_LIBRARY"), "needs the neutts package and its model")
    async def test_real_model_speaks_french(self):
        tts = NeuTTSProvider(NeuTTSConfig(library=os.environ["NEUTTS_LIBRARY"], language="fr-CA"))
        await tts.warmup()
        self.assertEqual(len(await tts.list_voices(language="fr")), 3)
        clip = await tts.synthesize("Le train part à 14 h 30.")
        self.assertGreater(clip.duration_seconds, 1)
        await tts.close()
