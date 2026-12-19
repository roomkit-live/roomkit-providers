"""Exercise the ZONOS3 native speech bridge with a local HTTP peer."""

from __future__ import annotations

import asyncio
import json
import os
import struct
import unittest
from contextlib import aclosing

import roomkit.voice.tts as tts_api
from roomkit import VoiceChannel
from roomkit.voice import TTSProvider
from roomkit.voice.backends.mock import MockVoiceBackend
from roomkit_providers.tts.zonos import ZonosTTSConfig, ZonosTTSProvider


class ZonosTests(unittest.IsolatedAsyncioTestCase):
    def test_roomkit_treats_zonos_as_a_sentence_provider(self):
        tts = ZonosTTSProvider(ZonosTTSConfig(voice="preset"))
        self.assertIsInstance(tts, TTSProvider)
        self.assertEqual(tts.name, "ZonosTTS")
        self.assertEqual(tts.default_voice, "preset")
        self.assertTrue(tts.supports_sentence_synthesis)
        self.assertEqual(tts.supports_streaming_input, not hasattr(tts_api, "TTSMode"))
        channel = VoiceChannel("voice", tts=tts, backend=MockVoiceBackend())
        self.assertTrue(channel.supports_streaming_delivery)

    def test_rejects_invalid_options_and_masks_credentials(self):
        for options in (
            {"base_url": "https://user:hidden@localhost"},
            {"base_url": "http://example.org"},
            {"session_id": "hidden\nheader"},
            {"language": "fr-CA"},
            {"speaker_mode": "invalid"},
            {"silence_prefill_frames": 31},
            {"speaking_rate_bucket": 30},
        ):
            with self.assertRaises(ValueError) as refused:
                ZonosTTSProvider(ZonosTTSConfig(**options))
            self.assertNotIn("hidden", str(refused.exception))

    async def test_session_catalog_and_pcm_stream(self):
        requests = []

        async def handle(reader, writer):
            path = (await reader.readline()).split()[1]
            headers = {}
            while line := (await reader.readline()).strip():
                key, value = line.split(b":", 1)
                headers[key.lower()] = value.strip()
            body = await reader.readexactly(int(headers.get(b"content-length", 0)))
            requests.append((path, headers, body))
            if path == b"/v2/speakers":
                payload = b'{"speakers":[{"id":"cached","label":"Reader","scope":"session"}]}'
                mime = b"application/json"
            else:
                payload = struct.pack("<ff", -1.0, 0.5)
                mime = (
                    b"audio/pcm\r\nX-Audio-Format: float32\r\nX-Audio-Channels: 1"
                    b"\r\nX-Audio-Sample-Rate: 44100"
                )
            writer.write(
                b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: "
                + mime
                + b"\r\nContent-Length: "
                + str(len(payload)).encode()
                + b"\r\n\r\n"
                + payload
            )
            await writer.drain()
            writer.close()
            await writer.wait_closed()

        async with await asyncio.start_server(handle, "127.0.0.1", 0) as server:
            port = server.sockets[0].getsockname()[1]
            config = ZonosTTSConfig(
                base_url=f"http://127.0.0.1:{port}",
                session_id="private-session",
                access_token="private-token",
                language="fr",
            )
            self.assertNotIn("private", repr(config) + config.model_dump_json())
            tts = ZonosTTSProvider(config)
            try:
                (voice,) = await tts.list_voices(query="read")
                self.assertEqual(voice.attributes["scope"], "session")
                frames = [f async for f in tts.synthesize_stream("Bonjour", voice=voice.id)]
            finally:
                await tts.close()
        self.assertEqual([path for path, _, _ in requests], [b"/v2/speakers", b"/v2/generate"])
        for _, headers, _ in requests:
            self.assertEqual(headers[b"x-tts-session-id"], b"private-session")
            self.assertEqual(headers[b"authorization"], b"Bearer private-token")
        body = json.loads(requests[1][2])
        self.assertEqual(body["speaker_embedding_id"], "cached")
        self.assertEqual(body["language"], "fr_fr")
        self.assertNotIn("condition_buckets", body)
        self.assertNotIn("silence_prefill_frames", body)
        self.assertEqual(b"".join(f.data for f in frames), struct.pack("<hh", -32767, 16384))
        self.assertTrue(all(f.sample_rate == 44100 for f in frames))
        self.assertEqual(sum(f.is_final for f in frames), 1)
        self.assertTrue(frames[-1].is_final)

    @unittest.skipUnless(os.getenv("ZONOS3_TEST_URL"), "needs ZONOS3 Mini presets")
    async def test_live_gaspard_interruption_and_new_turn(self):
        tts = ZonosTTSProvider(
            ZonosTTSConfig(
                base_url=os.environ["ZONOS3_TEST_URL"],
                language="fr-FR",
                speaker_mode="embedding",
                seed=42,
            )
        )

        async def sentences():
            yield "Je vais vérifier les disponibilités de la semaine prochaine."
            self.fail("read ahead before playback")

        try:
            await tts.warmup()
            (voice,) = await tts.list_voices(language="fr", gender="male", query="Gaspard")
            adapter = tts_api.StreamingTTSAdapter(tts) if hasattr(tts_api, "TTSMode") else tts
            async with aclosing(
                adapter.synthesize_stream_input(sentences(), voice=voice.id)
            ) as audio:
                first = await anext(audio)
                self.assertTrue(first.data)
                self.assertFalse(first.is_final)
            clip = await tts.synthesize("Merci.", voice=voice.id)
            self.assertGreater(clip.duration_seconds, 0)
        finally:
            await tts.close()
