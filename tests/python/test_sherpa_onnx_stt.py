"""Test the optional runtime boundary and real offline exports when installed."""

import asyncio
import os
import unittest
from importlib.metadata import PackageNotFoundError
from pathlib import Path
from unittest.mock import patch

from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk
from roomkit_providers import _speech_runtime
from roomkit_providers.local_models import SHERPA_ONNX_STT
from roomkit_providers.stt.sherpa_onnx import SherpaOnnxSTTConfig, SherpaOnnxSTTProvider


class Configuration(unittest.TestCase):
    def test_model_kind_matches_the_sdk_registry(self):
        self.assertEqual(SherpaOnnxSTTConfig.local_model_kind, SHERPA_ONNX_STT)

    def test_catalog_and_manual_settings(self):
        config = SherpaOnnxSTTConfig(stream_language="auto", tail_padding_s=1.5)
        self.assertEqual(config.local_model_kind, "sherpa-onnx-stt")
        self.assertEqual(config.num_threads, 2)
        self.assertEqual(config.sample_rate, 16000)
        self.assertEqual(config.provider, "cpu")
        self.assertEqual(config.model_dump()["tail_padding_s"], 1.5)
        self.assertEqual(config.model_dump()["stream_language"], "auto")
        self.assertTrue(config.enable_endpoint_detection)
        self.assertEqual(SherpaOnnxSTTConfig(provider="cuda").provider, "cuda")

    def test_qwen3_uses_a_frontend_and_tokenizer_directory(self):
        config = SherpaOnnxSTTConfig(
            mode="qwen3_asr", conv_frontend="front.onnx", tokenizer="tokenizer", language="fr"
        )
        self.assertEqual(config.conv_frontend, "front.onnx")
        self.assertEqual(config.tokenizer, "tokenizer")
        self.assertEqual(config.tokens, "")

    def test_settings_cannot_select_the_library(self):
        for options in (
            {"library": "alternate.so"},
            {"mode": "unknown"},
            {"tail_padding_s": float("nan")},
            {"rule2_min_trailing_silence": -0.1},
            {"sample_rate": 0},
            {"num_threads": 0},
        ):
            with self.subTest(options=options), self.assertRaises(ValueError):
                SherpaOnnxSTTConfig(**options)

    def test_optional_dependency_is_only_needed_by_the_provider(self):
        with patch.object(_speech_runtime, "distribution", side_effect=PackageNotFoundError):
            with self.assertRaisesRegex(ImportError, r"roomkit-providers\[sherpa-onnx\]"):
                SherpaOnnxSTTProvider(SherpaOnnxSTTConfig())
            with self.assertRaisesRegex(ImportError, "CUDA wheel"):
                SherpaOnnxSTTProvider(SherpaOnnxSTTConfig(provider="cuda"))
        with patch.object(_speech_runtime, "distribution") as installed:
            installed.return_value.version = "1.0.0"
            with self.assertRaisesRegex(ImportError, "2.0.4"):
                SherpaOnnxSTTProvider(SherpaOnnxSTTConfig())


class Recognition(unittest.IsolatedAsyncioTestCase):
    async def test_qwen3_checks_each_language_before_loading_the_model(self):
        config = SherpaOnnxSTTConfig(mode="qwen3_asr", language="")
        try:
            provider = SherpaOnnxSTTProvider(config)
        except ImportError as error:
            self.skipTest(str(error))
        self.addAsyncCleanup(provider.close)
        self.assertFalse(provider.supports_streaming)
        self.assertTrue(provider.supports_language_override)
        audio = AudioChunk(data=b"\x00\x00")
        with self.assertRaisesRegex(ValueError, "Qwen3-ASR language"):
            await provider.transcribe(audio, language="xx")
        with self.assertRaisesRegex(ProviderError, "encoder"):
            await provider.transcribe(audio, language="fr-CA")

    async def test_offline_mode_and_lazy_loading(self):
        try:
            provider = SherpaOnnxSTTProvider(SherpaOnnxSTTConfig(mode="moonshine"))
        except ImportError as error:
            self.skipTest(str(error))
        self.addAsyncCleanup(provider.close)
        self.assertEqual(provider.name, "SherpaOnnxSTT")
        self.assertTrue(provider.supports_batch_previews)
        self.assertFalse(provider.supports_streaming)
        self.assertFalse(provider.supports_language_override)

        async def samples():
            yield AudioChunk(data=b"")

        with self.assertRaisesRegex(ValueError, "transcribe"):
            await anext(provider.transcribe_stream(samples()))
        with self.assertRaisesRegex(ValueError, "PCM16"):
            await provider.transcribe(AudioChunk(data=b"\x00"))
        with self.assertRaisesRegex(ProviderError, "encoder"):
            await provider.warmup()
        await provider.close()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            await provider.warmup()

    @unittest.skipUnless(
        os.environ.get("SHERPA_STT_CATALOG_MODEL") and os.environ.get("SHERPA_STT_TEST_PCM"),
        "requires a local catalog model and a mono 16 kHz PCM16 utterance",
    )
    async def test_local_export_in_two_concurrent_sessions(self):
        pcm = await asyncio.to_thread(Path(os.environ["SHERPA_STT_TEST_PCM"]).read_bytes)
        cfg = SherpaOnnxSTTConfig.from_local_model(os.environ["SHERPA_STT_CATALOG_MODEL"])
        provider = SherpaOnnxSTTProvider(cfg)
        self.addAsyncCleanup(provider.close)

        async def run():
            return (await provider.transcribe(AudioChunk(data=pcm))).text

        first, second = await asyncio.gather(run(), run())
        self.assertTrue(first)
        self.assertEqual(first, second)
        if provider.supports_streaming:

            async def chunks():
                for position in range(0, len(pcm), 640):
                    yield AudioChunk(data=pcm[position : position + 640])

            results = [r async for r in provider.transcribe_stream(chunks())]
            self.assertTrue(results[-1].is_final)
            self.assertEqual(" ".join(r.text for r in results if r.is_final), first)
