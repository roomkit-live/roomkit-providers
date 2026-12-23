"""Deepgram settings and wire behavior, without contacting a speech service."""

import asyncio
import json
import secrets
import unittest
from urllib.parse import parse_qs, urlsplit

import websockets
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers import _native
from roomkit_providers.stt import STTError
from roomkit_providers.stt.deepgram import DeepgramSTTConfig, DeepgramSTTProvider
from test_meta_providers import http


class Configuration(unittest.TestCase):
    def test_nova_defaults_and_privacy(self):
        key = secrets.token_hex(16)
        settings = DeepgramSTTConfig(api_key=key, tag="private-tag", keywords=["private-word"])
        self.assertEqual((settings.model, settings.language), ("nova-2", "en"))
        self.assertEqual(settings.endpointing, 300)
        self.assertNotIn(key, settings.model_dump_json())
        self.assertNotIn(key, repr(settings))
        self.assertNotIn("private", repr(settings))

    def test_native_options_survive_serialization(self):
        settings = DeepgramSTTConfig(
            api_key=secrets.token_hex(16), model="nova-3", diarize_model="latest", endpointing=100
        )
        self.assertEqual(settings.model_dump()["diarize_model"], "latest")
        self.assertEqual(settings.model_dump()["endpointing"], 100)
        self.assertTrue(DeepgramSTTProvider(settings).supports_diarization)

    def test_unknown_options_cannot_disappear(self):
        with self.assertRaises(ValueError):
            DeepgramSTTConfig(api_key=secrets.token_hex(16), diarization_model="latest")

    def test_reject_conflicts_and_bad_credentials(self):
        with self.assertRaisesRegex(ValueError, "exclusive"):
            DeepgramSTTConfig(api_key=secrets.token_hex(16), diarize=True, diarize_model="latest")
        for key in ("", " ", "invalid\nheader"):
            with self.assertRaises(ValueError):
                DeepgramSTTConfig(api_key=key, model="nova-3")


class Input(unittest.IsolatedAsyncioTestCase):
    async def test_reject_unsupported_audio_before_connecting(self):
        stt = DeepgramSTTProvider(DeepgramSTTConfig(api_key=secrets.token_hex(16)))
        self.addAsyncCleanup(stt.close)
        for clip in (AudioFrame(data=bytes(4), sample_width=4), AudioChunk(b"", format="mp3")):
            with self.assertRaisesRegex(ValueError, "PCM|16-bit"):
                await stt.transcribe(clip)
        with self.assertRaisesRegex(ValueError, "HTTP"):
            await stt.transcribe(AudioContent(url="data:audio/wav;base64,AA=="))


class LocalConfig(DeepgramSTTConfig, vendor="deepgram"):
    test_peer: str


CHANNEL = {
    "alternatives": [
        {
            "transcript": "Hi! Yes.",
            "confidence": 0.97,
            "words": [
                {
                    "speaker": 0,
                    "word": "hi",
                    "punctuated_word": "Hi!",
                    "language": "en",
                    "start": 0,
                    "end": 0.2,
                },
                {
                    "speaker": 1,
                    "word": "yes",
                    "punctuated_word": "Yes.",
                    "language": "es",
                    "start": 0.3,
                    "end": 0.6,
                },
            ],
        }
    ]
}


async def samples():
    yield AudioChunk(bytes(8), sample_rate=24000, channels=2)


@unittest.skipUnless(hasattr(_native, "_scripted"), "needs the binding's testing feature")
class Wire(unittest.IsolatedAsyncioTestCase):
    def provider(self, address, **options):
        config = LocalConfig(api_key=secrets.token_hex(16), test_peer=address, **options)
        provider = DeepgramSTTProvider(config)
        self.addAsyncCleanup(provider.close)
        return provider

    def check_turn(self, event):
        self.assertTrue(event.is_final)
        self.assertEqual((event.text, event.confidence, event.language), ("Hi! Yes.", 0.97, "en"))
        self.assertEqual(
            [(s.speaker, s.text, s.start_ms, s.end_ms) for s in event.segments],
            [("0", "Hi!", 0, 200), ("1", "Yes.", 300, 600)],
        )

    async def test_batch_keeps_format_privacy_and_delegates_remote_fetch(self):
        reply = {"results": {"channels": [CHANNEL]}}
        async with http(reply, reply, {}) as (url, wire):
            stt = self.provider(
                urlsplit(url).netloc,
                multichannel=True,
                mip_opt_out=True,
                redact=["pci", "ssn"],
                extra=["context:demo"],
                filler_words=True,
                profanity_filter=True,
                diarize_model="latest",
            )
            remote = AudioContent(url="https://example.invalid/audio.wav")
            self.check_turn(await stt.transcribe(remote, language="es"))
            frame = AudioFrame(data=bytes(8), sample_rate=24000, channels=2)
            self.check_turn(await stt.transcribe(frame))
            self.assertEqual((await stt.transcribe(AudioChunk(bytes(2)))).text, "")
        self.assertEqual(len(wire), 3)
        for index, (heading, data) in enumerate(wire[:2]):
            query = parse_qs(urlsplit(heading.split()[1]).query)
            self.assertEqual(query["model"], ["nova-2"])
            self.assertEqual(query["language"], [["es"], ["en"]][index])
            self.assertEqual(query["multichannel"], ["false"])
            self.assertEqual(query["diarize_model"], ["latest"])
            self.assertEqual(query["redact"], ["pci", "ssn"])
            self.assertEqual(query["extra"], ["context:demo"])
            for flag in ("filler_words", "mip_opt_out", "profanity_filter"):
                self.assertEqual(query[flag], ["true"])
            if index == 0:
                self.assertNotIn("encoding", query)
                self.assertEqual(json.loads(data), {"url": remote.url})
            else:
                self.assertEqual((query["channels"], query["sample_rate"]), (["2"], ["24000"]))
                self.assertEqual(query["encoding"], ["linear16"])
                self.assertEqual(data, frame.data)

    async def test_batch_refusal_does_not_disclose_query_or_body(self):
        for code in (401, 429, 503):
            private = secrets.token_hex(12)
            async with http((code, {"error": private})) as (url, _):
                stt = self.provider(urlsplit(url).netloc, extra=[private])
                with self.assertRaises(STTError) as failure:
                    await stt.transcribe(AudioChunk(bytes(2)))
            error = failure.exception
            self.assertEqual(error.status_code, code)
            self.assertEqual(error.retryable, code != 401)
            self.assertNotIn(private, str(error))

    async def test_nova_wire_options_and_final_after_input_ends(self):
        requests = []

        async def peer(socket):
            requests.append((socket.request.path, await socket.recv(), await socket.recv()))
            for final in (False, True):
                await socket.send(
                    json.dumps(
                        {
                            "type": "Results",
                            "channel": CHANNEL,
                            "is_final": final,
                            "speech_final": final,
                        }
                    )
                )

        async with asyncio.timeout(6), websockets.serve(peer, "127.0.0.1", 0) as server:
            for setting, expected in ((100, "100"), (False, "false"), (True, "true"), (0, "0")):
                stt = self.provider(
                    f"127.0.0.1:{server.sockets[0].getsockname()[1]}",
                    endpointing=setting,
                    diarize_model="latest",
                    keyterm=["one", "two"],
                    keywords=["hi:2"],
                    version="latest",
                    search=["yes"],
                    replace=["hi:hello"],
                    tag="demo",
                    redact=["ssn"],
                    mip_opt_out=True,
                    detect_entities=True,
                    numerals=True,
                    dictation=True,
                    smart_format=False,
                    vad_events=False,
                    utterance_end_ms=1200,
                )
                partial, final = [
                    r async for r in stt.transcribe_stream(samples(), language="multi")
                ]
                self.assertFalse(partial.is_final)
                self.assertFalse(partial.segments)
                self.assertTrue(final.is_speech_end)
                self.check_turn(final)
                path, data, end = requests.pop()
                self.assertEqual(data, bytes(8))
                self.assertEqual(json.loads(end), {"type": "CloseStream"})
                self.assertEqual(urlsplit(path).path, "/v1/listen")
                query = parse_qs(urlsplit(path).query)
                self.assertNotIn("diarize", query)
                self.assertEqual(query["keyterm"], ["one", "two"])
                for name, value in {
                    "endpointing": expected,
                    "diarize_model": "latest",
                    "channels": "2",
                    "sample_rate": "24000",
                    "language": "multi",
                    "smart_format": "false",
                    "keywords": "hi:2",
                    "search": "yes",
                    "replace": "hi:hello",
                    "redact": "ssn",
                    "version": "latest",
                    "tag": "demo",
                    "utterance_end_ms": "1200",
                    "vad_events": "false",
                    "mip_opt_out": "true",
                    "detect_entities": "true",
                    "numerals": "true",
                    "dictation": "true",
                }.items():
                    self.assertEqual(query[name], [value])

    async def test_websocket_refusal_keeps_the_status(self):
        async def reject(socket, request):
            return socket.respond(503, "private speech hint")

        async def unexpected(socket):
            self.fail("a rejected connection must not receive audio")

        async with (
            asyncio.timeout(6),
            websockets.serve(unexpected, "127.0.0.1", 0, process_request=reject) as server,
        ):
            stt = self.provider(f"127.0.0.1:{server.sockets[0].getsockname()[1]}")
            with self.assertRaises(STTError) as failure:
                await anext(stt.transcribe_stream(samples()))
            self.assertEqual(failure.exception.status_code, 503)
            self.assertTrue(failure.exception.retryable)
            self.assertNotIn("private", str(failure.exception))

    async def test_format_change_ends_the_stream(self):
        received = []

        async def peer(socket):
            try:
                async for message in socket:
                    received.append(message)
            except websockets.ConnectionClosed:
                pass

        async def changed():
            yield AudioChunk(bytes(4))
            yield AudioChunk(bytes(4), channels=2)

        async with asyncio.timeout(6), websockets.serve(peer, "127.0.0.1", 0) as server:
            stt = self.provider(f"127.0.0.1:{server.sockets[0].getsockname()[1]}")
            with self.assertRaisesRegex(ValueError, "fixed sample format"):
                await anext(stt.transcribe_stream(changed()))
        self.assertEqual(received, [bytes(4)])

    async def test_cancellation_closes_the_socket_and_stops_capture(self):
        ready = asyncio.Event()
        stopped = asyncio.Event()
        closed = asyncio.Event()

        async def peer(socket):
            await socket.recv()
            ready.set()
            await socket.wait_closed()
            closed.set()

        async def microphone():
            try:
                yield AudioChunk(bytes(8))
                await asyncio.Event().wait()
            finally:
                stopped.set()

        async with asyncio.timeout(6), websockets.serve(peer, "127.0.0.1", 0) as server:
            stt = self.provider(f"127.0.0.1:{server.sockets[0].getsockname()[1]}")
            stream = stt.transcribe_stream(microphone())
            task = asyncio.create_task(anext(stream))
            await ready.wait()
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
            await stopped.wait()
            await closed.wait()
