"""Exercise the native Gradium recognizer with a loopback speech service."""

import asyncio
import base64
import json
import secrets
import unittest

import websockets
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers import _native
from roomkit_providers.stt import STTError
from roomkit_providers.stt.gradium import GradiumSTTConfig, GradiumSTTProvider


class Configuration(unittest.TestCase):
    def test_settings_hide_secrets_and_reject_typos(self):
        key = secrets.token_hex(16)
        settings = GradiumSTTConfig(api_key=key, json_config={"hint": "private"})
        self.assertNotIn(key, settings.model_dump_json())
        self.assertNotIn(key, repr(settings))
        self.assertNotIn("private", repr(settings))
        for options in ({"region": "other"}, {"vad_steps": 0}, {"vad_step": 1}):
            with self.subTest(options=options), self.assertRaises(ValueError):
                GradiumSTTConfig(api_key=key, **options)

    def test_bad_credentials(self):
        for key in ("", " ", "invalid\nheader"):
            with self.assertRaises(ValueError):
                GradiumSTTConfig(api_key=key)


class Input(unittest.IsolatedAsyncioTestCase):
    async def test_invalid_audio_fails_before_connecting(self):
        stt = GradiumSTTProvider(GradiumSTTConfig(api_key=secrets.token_hex(16)))
        self.addAsyncCleanup(stt.close)
        for clip in (
            AudioFrame(data=bytes(4), sample_width=4),
            AudioChunk(bytes(4), channels=2),
            AudioChunk(bytes(3)),
            AudioChunk(bytes(8), format="mp3"),
            AudioContent(url="https://example.invalid/audio"),
        ):
            with self.assertRaises(ValueError):
                await stt.transcribe(clip)


class LocalConfig(GradiumSTTConfig, vendor="gradium"):
    test_peer: str


async def send(socket, kind, **fields):
    await socket.send(json.dumps(dict(type=kind, **fields)))


async def samples():
    yield AudioChunk(bytes(2560), sample_rate=16000)


@unittest.skipUnless(hasattr(_native, "_scripted"), "requires a testing build")
class Wire(unittest.IsolatedAsyncioTestCase):
    async def local(self, peer, *, reject=None, **settings):
        server = await self.enterAsyncContext(
            websockets.serve(peer, "127.0.0.1", 0, process_request=reject)
        )
        config = LocalConfig(
            api_key=secrets.token_hex(16),
            test_peer=f"127.0.0.1:{server.sockets[0].getsockname()[1]}",
            **settings,
        )
        stt = GradiumSTTProvider(config)
        self.addAsyncCleanup(stt.close)
        return stt

    async def test_batch_preserves_first_and_last_samples_and_language(self):
        wire = []
        audio = bytearray()

        async def peer(socket):
            wire.append((socket.request.path, json.loads(await socket.recv())))
            await send(socket, "ready")
            async for message in socket:
                event = json.loads(message)
                if event["type"] == "end_of_stream":
                    break
                audio.extend(base64.b64decode(event["audio"]))
            await send(socket, "text", text="Hel", start_s=0)
            await send(socket, "text", text="Hello.", start_s=0)
            await send(socket, "end_of_stream")

        stt = await self.local(peer, language="en", json_config={"custom": True})
        pcm = b"\x01\x02" * 1300
        async with asyncio.timeout(5):
            result = await stt.transcribe(AudioChunk(pcm, sample_rate=16000), language="es")
        self.assertEqual(result.text, "Hello.")
        self.assertEqual(audio, pcm)
        [(path, setup)] = wire
        self.assertEqual(path, "/api/speech/asr")
        self.assertEqual(setup["input_format"], "pcm_16000")
        self.assertEqual(setup["json_config"]["language"], "es")
        self.assertTrue(setup["json_config"]["custom"])

    async def test_websocket_refusal_is_retryable_without_disclosing_body(self):
        async def reject(socket, request):
            return socket.respond(503, "private speech hint")

        async def unexpected(socket):
            self.fail("WebSocket should not open")

        stt = await self.local(unexpected, reject=reject)
        async with asyncio.timeout(5):
            with self.assertRaises(STTError) as failure:
                await anext(stt.transcribe_stream(samples()))
        self.assertEqual(failure.exception.status_code, 503)
        self.assertTrue(failure.exception.retryable)
        self.assertNotIn("private", str(failure.exception))

    async def test_two_turns_on_one_connection_and_final_words_during_flush(self):
        resume = asyncio.Event()
        observed = []
        received = []

        async def peer(socket):
            observed.append(json.loads(await socket.recv()))
            await send(socket, "ready")
            for index, word in enumerate(("Hello", "Here"), start=1):
                audio = json.loads(await socket.recv())
                received.append(base64.b64decode(audio["audio"]))
                await send(socket, "text", text=word, start_s=index)
                for probability in (0.85, 0.1, 0.65, 0.75, 0.85):
                    await send(
                        socket,
                        "step",
                        vad=[{"horizon_s": 2.0, "inactivity_prob": probability}],
                    )
                observed.append(json.loads(await socket.recv()))
                await send(socket, "flushed", flush_id=index + 10)
                await send(socket, "text", text="again.", start_s=index + 0.5)
                await send(socket, "flushed", flush_id=index)
            observed.append(json.loads(await socket.recv()))
            await send(socket, "end_of_stream")

        async def microphone():
            for index in (1, 2):
                for _ in range(8):
                    yield AudioChunk(bytes([index, 0]) * 160, sample_rate=16000)
                await resume.wait()
                resume.clear()

        stt = await self.local(peer, connect_buffer_ms=0, vad_threshold=0.5, vad_steps=3)
        self.assertTrue(stt.keeps_stream_across_turns)
        self.assertTrue(stt.supports_speech_end)
        self.assertTrue(stt.supports_language_override)
        turns = []
        starts = []
        async with asyncio.timeout(5):
            async for event in stt.transcribe_stream(microphone()):
                if event.is_speech_start:
                    starts.append(event.text)
                if event.is_final:
                    self.assertTrue(event.is_speech_end)
                    turns.append(event.text)
                    resume.set()
        self.assertEqual(starts, ["Hello", "Here"])
        self.assertEqual(turns, ["Hello again.", "Here again."])
        self.assertEqual(received, [bytes([i, 0]) * 1280 for i in (1, 2)])
        self.assertEqual(
            observed[1:],
            [
                {"type": "flush", "flush_id": 1},
                {"type": "flush", "flush_id": 2},
                {"type": "end_of_stream"},
            ],
        )

    async def test_timeout_while_waiting_for_the_final_result(self):
        end = asyncio.Event()

        async def peer(socket):
            await socket.recv()
            await send(socket, "ready")
            await socket.recv()
            if json.loads(await socket.recv())["type"] == "end_of_stream":
                end.set()
            await socket.wait_closed()

        stt = await self.local(peer, timeout_s=0.25)
        async with asyncio.timeout(4):
            with self.assertRaises(STTError) as failure:
                await stt.transcribe(AudioChunk(bytes(2560), sample_rate=16000))
        self.assertTrue(end.is_set())
        self.assertTrue(failure.exception.retryable)

    async def test_stop_after_a_partial_releases_capture_and_connection(self):
        stopped = asyncio.Event()
        disconnected = asyncio.Event()

        async def peer(socket):
            await socket.recv()
            await send(socket, "ready")
            await socket.recv()
            await send(socket, "text", text="Hello", start_s=0)
            await socket.wait_closed()
            disconnected.set()

        async def microphone():
            try:
                yield AudioChunk(bytes(2560), sample_rate=16000)
                await asyncio.Event().wait()
            finally:
                stopped.set()

        stt = await self.local(peer, connect_buffer_ms=0)
        async with asyncio.timeout(5):
            turns = stt.transcribe_stream(microphone())
            self.assertFalse((await anext(turns)).is_final)
            await turns.aclose()
            await stopped.wait()
            await disconnected.wait()

    async def test_prebuffer_counts_audio_before_connecting(self):
        connected = asyncio.Event()
        audio = bytearray()

        async def peer(socket):
            await socket.recv()
            connected.set()
            await send(socket, "ready")
            async for message in socket:
                event = json.loads(message)
                if event["type"] == "end_of_stream":
                    break
                audio.extend(base64.b64decode(event["audio"]))
            await send(socket, "end_of_stream")

        async def microphone():
            # A zero-sized keepalive does not count towards the requested buffer.
            yield AudioChunk(bytes(320), sample_rate=16000)
            yield AudioChunk(b"", sample_rate=8000)
            self.assertFalse(connected.is_set())
            yield AudioChunk(bytes(320), sample_rate=16000)
            await connected.wait()
            yield AudioChunk(b"", is_final=True)

        stt = await self.local(peer, connect_buffer_ms=20)
        async with asyncio.timeout(5):
            results = [event async for event in stt.transcribe_stream(microphone())]
        self.assertEqual(results, [])
        self.assertEqual(audio, bytes(640))

    async def test_short_buffered_stream_drains_once(self):
        async def peer(socket):
            await socket.recv()
            await send(socket, "ready")
            await socket.recv()
            await send(socket, "text", text="Hello", start_s=0.0)
            for _ in range(3):
                await send(socket, "step", vad=[{"horizon_s": 2.0, "inactivity_prob": 0.8}])
            await send(socket, "text", text="again.", start_s=0.4)
            await socket.recv()
            await send(socket, "end_of_stream")

        stt = await self.local(peer, connect_buffer_ms=300, vad_threshold=0.9, vad_steps=10)
        async with asyncio.timeout(5):
            turns = [r.text async for r in stt.transcribe_stream(samples()) if r.is_final]
        self.assertEqual(turns, ["Hello again."])

    async def test_timeout_after_audio_when_the_server_stops_sending_steps(self):
        received = asyncio.Event()

        async def peer(socket):
            await socket.recv()
            await send(socket, "ready")
            await socket.recv()
            received.set()
            await socket.wait_closed()

        async def microphone():
            while True:
                yield AudioChunk(bytes(2560), sample_rate=16000)
                await asyncio.sleep(0.08)

        stt = await self.local(peer, timeout_s=0.25, connect_buffer_ms=0)
        async with asyncio.timeout(2):
            with self.assertRaises(STTError) as failure:
                await anext(stt.transcribe_stream(microphone()))
        self.assertTrue(received.is_set())
        self.assertTrue(failure.exception.retryable)

    async def test_idle_microphone_between_confirmed_turns_does_not_time_out(self):
        pause = asyncio.Event()

        async def peer(socket):
            await socket.recv()
            await send(socket, "ready")
            await socket.recv()
            await send(socket, "text", text="Hello", start_s=0)
            await send(socket, "step", vad=[{"horizon_s": 2.0, "inactivity_prob": 0.95}])
            flush = json.loads(await socket.recv())
            await send(socket, "flushed", flush_id=flush["flush_id"])
            await socket.recv()
            await socket.recv()
            await send(socket, "text", text="Again", start_s=1)
            await send(socket, "end_of_stream")

        async def microphone():
            yield AudioChunk(bytes(2560), sample_rate=16000)
            await pause.wait()
            await asyncio.sleep(0.5)
            yield AudioChunk(bytes(2560), sample_rate=16000)

        stt = await self.local(peer, timeout_s=0.25, vad_steps=1, connect_buffer_ms=0)
        turns = []
        async with asyncio.timeout(5):
            async for result in stt.transcribe_stream(microphone()):
                if result.is_final:
                    turns.append(result.text)
                    pause.set()
        self.assertEqual(turns, ["Hello", "Again"])
