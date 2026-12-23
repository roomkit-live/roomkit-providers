"""Rime speech recognition against a loopback WebSocket service."""

import asyncio
import base64
import io
import json
import secrets
import wave
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk
from roomkit_providers.stt import STTError
from roomkit_providers.stt.rime import RimeSTTConfig, RimeSTTProvider


async def start(ws):
    envelope = json.loads(await ws.recv())
    await ws.send('{"started":{}}')
    return envelope["start"]


async def consume(ws):
    data = bytearray()
    while "audio" in (msg := json.loads(await ws.recv())):
        data.extend(base64.b64decode(msg["audio"], validate=True))
    if msg != {"end": {}}:
        raise AssertionError("missing end marker")
    return data


class RimeSpeech(IsolatedAsyncioTestCase):
    def setUp(self):
        self.key = secrets.token_hex(16)

    def provider(self, **settings):
        client = RimeSTTProvider(RimeSTTConfig(api_key=self.key, **settings))
        self.addAsyncCleanup(client.close)
        return client

    async def local(self, peer, **settings):
        server = await self.enterAsyncContext(websockets.serve(peer, "127.0.0.1", 0))
        url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}"
        return self.provider(websocket_url=url, **settings)

    def test_configuration(self):
        cfg = RimeSTTConfig(api_key=self.key, context_terms=["private"])
        self.assertEqual(cfg.language, "en")
        self.assertNotIn(self.key, cfg.model_dump_json())
        self.assertNotIn(self.key, repr(cfg))
        self.assertNotIn("private", repr(cfg))
        self.assertEqual(
            cfg.supported_languages(),
            set("ar cmn de en es fr hi id it ja ko nl pt".split()),
        )
        for bad in (
            dict(timeout_s=121),
            dict(context_terms=["é" * 513]),
            dict(context_terms=[" "]),
            dict(mode="raw"),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.provider(**bad)

        with self.assertRaisesRegex(RuntimeError, "secure WebSocket"):
            self.provider(websocket_url="ws://example.com")

    async def test_detection_and_overrides_are_per_utterance(self):
        requests = []

        async def peer(ws):
            self.assertEqual(ws.request.headers["Authorization"], f"Bearer {self.key}")
            requests.append(await start(ws))
            self.assertEqual(await consume(ws), bytes(3200))
            await ws.send('{"done":{"text":"Bonjour","language":{"tag":"fr"}}}')

        client = await self.local(peer, language="auto", context_terms=["RoomKit"])
        self.assertTrue(client.supports_streaming)
        self.assertFalse(client.supports_speech_end)
        self.assertFalse(client.keeps_stream_across_turns)
        for language in ("fr-CA", "zh-Hant", None):
            result = await client.transcribe(AudioChunk(bytes(3200)), language=language)
            self.assertEqual(result.language, "fr")
        self.assertEqual(requests[0]["language"], "fr")
        self.assertEqual(requests[1]["language"], "cmn")
        self.assertNotIn("language", requests[2])
        self.assertEqual(requests[2]["contextTerms"], ["RoomKit"])

    async def test_inline_wav_and_invalid_input(self):
        async def peer(ws):
            await start(ws)
            self.assertEqual(await consume(ws), b"\x02\0" * 1600)
            await ws.send('{"done":{}}')

        client = await self.local(peer)
        buf = io.BytesIO()
        with wave.open(buf, "wb") as wav:
            wav.setparams((2, 2, 8000, 0, "NONE", ""))
            wav.writeframes(b"\1\0\3\0" * 800)
        encoded = base64.b64encode(buf.getvalue()).decode()
        result = await client.transcribe(
            AudioContent(url=f"data:audio/wav;base64,{encoded}", mime_type="audio/wav")
        )
        self.assertEqual(result.text, "")
        for url in ("https://invalid.example/test.wav", "data:audio/wav;base64,AAAA"):
            with self.assertRaises(ValueError):
                await client.transcribe(AudioContent(url=url, mime_type="audio/wav"))
        with self.assertRaises(ValueError):
            await client.transcribe(AudioChunk(b"x"))

    async def test_revisions_replace_text_during_recording(self):
        heard = asyncio.Event()

        async def peer(ws):
            settings = await start(ws)
            self.assertEqual(settings["mode"], "TRANSCRIPTION_MODE_TAGGED")
            await ws.recv()
            await ws.send('{"hypothesis":{"text":"bon"}}')
            await ws.send('{"hypothesis":{"text":"bonjour"}}')
            await consume(ws)
            await ws.send('{"done":{"text":"Bonjour."}}')

        async def mic():
            yield AudioChunk(bytes(32))
            await asyncio.wait_for(heard.wait(), 2)

        client = await self.local(peer, language="fr", mode="tagged")
        events = []
        async for event in client.transcribe_stream(mic()):
            events.append((event.text, event.is_final))
            if event.text == "bonjour":
                heard.set()
        self.assertEqual(events, [("bon", False), ("bonjour", False), ("Bonjour.", True)])

    async def test_service_error_preserves_only_safe_fields(self):
        async def peer(ws):
            await start(ws)
            await consume(ws)
            await ws.send('{"hypothesis":{"text":"unfinished"}}')
            await ws.send(
                '{"error":{"kind":"unavailable","requestId":"stt-2","message":"private"}}'
            )

        client = await self.local(peer)
        with self.assertRaises(STTError) as failure:
            await client.transcribe(AudioChunk(bytes(32)))
        self.assertEqual(failure.exception.error_type, "unavailable")
        self.assertEqual(failure.exception.request_id, "stt-2")
        self.assertTrue(failure.exception.retryable)
        self.assertNotIn("private", str(failure.exception))

    async def test_broken_microphone_does_not_finalize_the_turn(self):
        received = asyncio.Event()

        async def peer(ws):
            await start(ws)
            await ws.recv()
            received.set()
            await ws.wait_closed()

        async def mic():
            yield AudioChunk(bytes(32))
            await received.wait()
            raise ValueError("input failure")

        client = await self.local(peer, final_timeout_s=5)
        before = asyncio.get_running_loop().time()
        with self.assertRaisesRegex(ValueError, "input failure"):
            _ = [result async for result in client.transcribe_stream(mic())]
        self.assertLess(asyncio.get_running_loop().time() - before, 2)

    async def test_close_interrupts_idle_audio(self):
        idle = asyncio.Event()

        async def peer(ws):
            await start(ws)
            await ws.recv()
            idle.set()
            await ws.wait_closed()

        async def mic():
            yield AudioChunk(bytes(32))
            await asyncio.Event().wait()

        client = await self.local(peer)
        async with asyncio.timeout(2):
            task = asyncio.create_task(anext(client.transcribe_stream(mic())))
            await idle.wait()
            await client.close()
            with self.assertRaises(STTError) as failure:
                await task
        self.assertEqual(failure.exception.error_type, "cancelled")
