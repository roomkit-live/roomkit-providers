"""Exercise both sides of the native speech bridge without a network or device."""

from __future__ import annotations

import asyncio
import base64
import io
import os
import unittest
import wave
from contextlib import aclosing

import roomkit.voice.tts as tts_api
from roomkit import VoiceChannel
from roomkit.providers.ai import ProviderError
from roomkit.voice import TTSProvider
from roomkit.voice.backends.mock import MockVoiceBackend
from roomkit.voice.tts import PhononTTSConfig as RoomKitPhononTTSConfig
from roomkit_providers.tts.phonon import PhononTTSConfig, PhononTTSProvider

_MISSING = "./no-such-phonon-directory"


class PhononTests(unittest.IsolatedAsyncioTestCase):
    def test_accepts_either_config_and_keeps_the_built_options(self):
        for cls in (RoomKitPhononTTSConfig, PhononTTSConfig):
            config = cls(model=_MISSING, language="fr", voice="Noémie")
            provider = PhononTTSProvider(config)
            config.voice = "changed"
            self.assertIsInstance(provider, TTSProvider)
            self.assertEqual(provider.name, "PhononTTS")
            self.assertEqual(provider.default_voice, "Noémie")
            self.assertTrue(provider.supports_sentence_synthesis)
            self.assertEqual(provider.supports_streaming_input, not hasattr(tts_api, "TTSMode"))
        self.assertIsNone(PhononTTSProvider().default_voice)

    def test_automatic_speech_with_current_and_legacy_channels(self):
        tts = PhononTTSProvider(PhononTTSConfig(model=_MISSING))
        voice = VoiceChannel("voice", tts=tts, backend=MockVoiceBackend())
        self.assertTrue(voice.supports_streaming_delivery)
        if hasattr(tts_api, "TTSMode"):
            batch = VoiceChannel("whole", tts=tts, backend=MockVoiceBackend(), tts_mode="batch")
            self.assertFalse(batch.supports_streaming_delivery)
            with self.assertRaises(ValueError):
                VoiceChannel("native", tts=tts, tts_mode="native")

    def test_rejects_incompatible_options_before_loading(self):
        with self.assertRaises(TypeError):
            PhononTTSProvider(object())
        for options in ({"language": "unknown"}, {"quant": "invalid"}, {"temperature": -1}):
            with self.assertRaises(ValueError):
                PhononTTSProvider(PhononTTSConfig(**options))

    async def test_silence_is_a_single_end_frame_or_a_playable_empty_wav(self):
        tts = PhononTTSProvider(PhononTTSConfig(model=_MISSING))
        frames = [f async for f in tts.synthesize_stream(" ")]
        self.assertEqual(len(frames), 1)
        self.assertEqual(frames[0].data, b"")
        self.assertTrue(frames[0].is_final)
        self.assertEqual(frames[0].sample_rate, 24000)
        clip = await tts.synthesize("")
        self.assertEqual(clip.mime_type, "audio/wav")
        self.assertEqual(clip.transcript, "")
        with wave.open(io.BytesIO(base64.b64decode(clip.url.split(",")[1]))) as wav:
            self.assertEqual(wav.getparams()[:4], (1, 2, 24000, 0))
        await tts.close()

    async def test_loading_errors_reach_each_caller_and_close_is_repeatable(self):
        tts = PhononTTSProvider(PhononTTSConfig(model=_MISSING))
        for call in (
            tts.warmup,
            tts.list_voices,
            lambda: tts.synthesize("Hello"),
            lambda: anext(tts.synthesize_stream("Hello")),
        ):
            with self.assertRaisesRegex(ProviderError, "no checkpoint"):
                await call()
        await tts.close()
        await tts.close()

    async def test_incremental_input_ends_once_and_preserves_the_source_error(self):
        tts = PhononTTSProvider(PhononTTSConfig(model=_MISSING))

        async def quiet():
            yield " "
            yield "!"

        async def broken():
            yield "unfinished"
            raise ValueError("source failed")

        frames = [f async for f in tts.synthesize_stream_input(quiet())]
        self.assertEqual([frame.is_final for frame in frames], [True])
        with self.assertRaisesRegex(ValueError, "source failed"):
            await anext(tts.synthesize_stream_input(broken()))
        await tts.close()

    async def test_cancelling_an_input_wait_releases_the_text_source(self):
        tts = PhononTTSProvider(PhononTTSConfig(model=_MISSING))
        waiting = asyncio.Event()
        done = asyncio.Event()

        async def paused():
            try:
                yield "unfinished"
                waiting.set()
                await asyncio.Event().wait()
            finally:
                done.set()

        stream = tts.synthesize_stream_input(paused())
        read = asyncio.create_task(anext(stream))
        await waiting.wait()
        read.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await read
        self.assertTrue(done.is_set())
        await tts.close()

    @unittest.skipUnless(os.getenv("PHONON_FR_TEST_DIR"), "needs a local French checkpoint")
    async def test_real_model_replies_before_input_ends_then_accepts_a_new_turn(self):
        tts = PhononTTSProvider(
            PhononTTSConfig(model=os.environ["PHONON_FR_TEST_DIR"], language="fr")
        )
        await tts.warmup()

        async def approved():
            yield "Bonjour"
            self.fail("the adapter read ahead before yielding speech")

        if hasattr(tts_api, "StreamingTTSAdapter"):
            adapter = tts_api.StreamingTTSAdapter(tts)
            async with aclosing(adapter.synthesize_stream_input(approved())) as frames:
                first = await anext(frames)
                self.assertTrue(first.data)
                self.assertFalse(first.is_final)
                self.assertEqual(first.sample_rate, 24000)

        async def sentence():
            yield "Bon"
            yield "jour !"
            self.fail("read beyond the sentence before yielding speech")

        async with aclosing(tts.synthesize_stream_input(sentence())) as frames:
            first = await anext(frames)
            self.assertTrue(first.data)
            self.assertEqual(first.sample_rate, 24000)
        clip = await tts.synthesize("À bientôt.")
        self.assertGreater(clip.duration_seconds, 0)
        await tts.close()
