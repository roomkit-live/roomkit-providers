"""Exercise Mistral's file and realtime protocols without microphone or network access."""

import asyncio
import base64
import json
import secrets
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers.stt import STTError
from roomkit_providers.stt.voxtral import VoxtralSTTConfig, VoxtralSTTProvider, VoxtralTurnDetection
from test_meta_providers import http

REALTIME = "voxtral-mini-transcribe-realtime-3-1"


async def microphone(stop=None):
    yield AudioChunk(bytes(3200))
    if stop is not None:
        await stop.wait()


async def send(ws, kind, **fields):
    await ws.send(json.dumps(dict(type=kind, **fields)))


async def negotiate(ws):
    await send(ws, "session.created")
    settings = json.loads(await ws.recv())["session"]
    await send(ws, "session.updated")
    return settings


class VoxtralSpeech(IsolatedAsyncioTestCase):
    def setUp(self):
        self.key = secrets.token_hex(16)

    def provider(self, **settings):
        client = VoxtralSTTProvider(VoxtralSTTConfig(api_key=self.key, **settings))
        self.addAsyncCleanup(client.close)
        return client

    async def local(self, peer, **settings):
        server = await self.enterAsyncContext(websockets.serve(peer, "127.0.0.1", 0))
        url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}"
        return self.provider(realtime_url=url, **settings)

    def test_config(self):
        defaults = VoxtralSTTConfig(api_key=self.key)
        self.assertEqual(defaults.realtime_model, REALTIME)
        self.assertEqual(defaults.model, "voxtral-mini-transcribe-3-1")
        for bad in ("", " ", self.key + "\n"):
            with self.assertRaises(ValueError) as failure:
                VoxtralSTTConfig(api_key=bad)
            self.assertNotIn(self.key, str(failure.exception))
        for bad in (
            dict(diarize=True),
            dict(unknown=True),
            dict(language="fr", languages=["fr", "en"]),
            dict(languages=["en"]),
            dict(languages=["en", "en-US"]),
            dict(languages=["hi", "fr"]),
            dict(speaker_references={"Name": b"test"}),
            dict(streaming_delay_ms=123, realtime_model=REALTIME),
            dict(turn_detection={"eager_end_threshold": 0.2}),
            dict(final_wait_ms=-1),
            dict(final_timeout_s=0),
            dict(diarized_pause_ms=0),
        ):
            with self.subTest(settings=bad), self.assertRaises(ValueError):
                self.provider(**bad)
        for name in ("", "speaker_1", "unknown", "UU", "PENDING", "23"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.provider(
                    diarize=True, turn_detection=None, speaker_references={name: b"voice"}
                )
        cfg = VoxtralSTTConfig(
            api_key=self.key,
            diarize=True,
            turn_detection=None,
            speaker_references={"Alex": b"voice"},
            context_bias=["private"],
            realtime_url="wss://test/private",
        )
        self.assertNotIn(self.key, cfg.model_dump_json())
        for secret in (self.key, "Alex", "private", "voice"):
            self.assertNotIn(secret, repr(cfg))

    def test_endpoint_and_fallback_wait(self):
        cfg = VoxtralSTTConfig(api_key=self.key, base_url="http://example.invalid/proxy/")
        self.assertEqual(
            cfg.stream_url,
            f"ws://example.invalid/proxy/v1/audio/transcriptions/realtime?model={REALTIME}",
        )
        self.assertAlmostEqual(cfg.final_wait_s, 0.58)
        self.assertAlmostEqual(cfg.next_turn_wait_s, 0.456)
        cfg = VoxtralSTTConfig(
            api_key=self.key,
            realtime_url="wss://example.invalid/live?region=test#fragment",
            final_wait_ms=30,
        )
        self.assertEqual(cfg.stream_url, f"wss://example.invalid/live?region=test&model={REALTIME}")
        self.assertEqual(cfg.next_turn_wait_s, 0.03)
        self.assertEqual(cfg.final_wait_s, cfg.next_turn_wait_s)

    async def test_file_timeout_releases_the_request(self):
        disconnected = asyncio.Event()

        async def stall(reader, writer):
            try:
                await reader.read()
                disconnected.set()
            finally:
                writer.close()

        async with asyncio.timeout(5), await asyncio.start_server(stall, "127.0.0.1", 0) as server:
            url = f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}"
            client = self.provider(base_url=url, timeout=0.25)
            with self.assertRaises(STTError) as caught:
                await client.transcribe(AudioChunk(bytes(640)))
            self.assertTrue(caught.exception.retryable)
            await disconnected.wait()

    async def test_recording_labels_multipart_and_language_override(self):
        result = {
            "language": "fr",
            "text": "Hello there",
            "segments": [
                {"speaker_id": "Speaker 1", "text": "Hello", "start": 0.12, "end": 1.01},
                {"speaker_id": "Alex", "text": "there", "start": 0.9, "end": 2},
            ],
        }
        async with http(result, result) as (url, wire):
            client = self.provider(
                base_url=url.removesuffix("/v1"),
                model="voxtral-small-transcribe-3-1",
                diarize=True,
                turn_detection=None,
                languages=["fr", "en"],
                speaker_references={"Alex": b"\xff\xfe\xfd"},
            )
            transcript = await client.transcribe(AudioFrame(data=bytes(640)))
            self.assertEqual([s.speaker for s in transcript.segments], ["1", "Alex"])
            self.assertEqual([s.start_ms for s in transcript.segments], [120, 900])
            self.assertEqual(transcript.language, "fr")
            heading, body = wire[0]
            self.assertIn("POST /v1/audio/transcriptions ", heading)
            self.assertIn("Bearer " + self.key, heading)
            self.assertIn(b'{"Alex":"//79"}', body)
            self.assertIn(b"RIFF", body)
            self.assertEqual(body.count(b'name="languages"'), 2)
            await client.transcribe(
                AudioContent(url="https://example.invalid/file.wav"), language="EN-us"
            )
            self.assertIn(b'name="file_url"', wire[1][1])
            self.assertIn(b"\r\nen\r\n", wire[1][1])
            self.assertNotIn(b'name="languages"', wire[1][1])

    async def test_upload_refusals(self):
        for status in (401, 429, 503):
            async with http((status, dict(type="overloaded", code=3051, message=self.key))) as (
                url,
                _,
            ):
                client = self.provider(base_url=url.removesuffix("/v1"))
                with self.assertRaises(STTError) as caught:
                    await client.transcribe(AudioContent(url="data:audio/wav;base64,AQID"))
                e = caught.exception
                self.assertEqual(
                    (e.status_code, e.retryable, e.code, e.error_type),
                    (status, status != 401, "3051", "overloaded"),
                )
                self.assertNotIn(self.key, str(e))

    async def test_two_turns_flush_before_microphone_stops(self):
        stop = asyncio.Event()
        received = []

        async def peer(ws):
            received.append(ws.request.path)
            received.append(await negotiate(ws))
            received.append(json.loads(await ws.recv())["type"])
            for word in ("One", "Two"):
                await send(ws, "turn.start")
                await send(ws, "transcription.text.delta", text=word)
                await send(ws, "turn.end")
                received.append(json.loads(await ws.recv())["type"])
                await send(ws, "transcription.text.delta", text="!")
                await send(ws, "transcription.flush_done")
            received.append(json.loads(await ws.recv())["type"])
            await send(ws, "transcription.done", text="One! Two!")

        client = await self.local(
            peer,
            realtime_model=REALTIME,
            language="en-US",
            turn_detection=VoxtralTurnDetection.aggressive(),
            final_wait_ms=10000,
        )
        self.assertTrue(client.keeps_stream_across_turns)
        finals = []
        async with asyncio.timeout(5):
            async for turn in client.transcribe_stream(microphone(stop)):
                if turn.is_final:
                    finals.append(turn.text)
                    if len(finals) == 2:
                        stop.set()
        self.assertEqual(finals, ["One!", "Two!"])
        self.assertIn("model=" + REALTIME, received[0])
        self.assertEqual(received[1]["language"], "en")
        self.assertEqual(received[1]["turn_detection"]["min_silence_ms"], 300)
        self.assertEqual(
            received[2:],
            [
                "input_audio.append",
                "input_audio.flush_now",
                "input_audio.flush_now",
                "input_audio.end",
            ],
        )

    async def test_diarization_closes_on_switch_and_pause_while_listening(self):
        stop = asyncio.Event()
        seen = []

        async def peer(ws):
            seen.append(await negotiate(ws))
            await ws.recv()
            for label, word in (("Alex", "Hi"), ("speaker_2", "Hel"), ("speaker_2", "lo")):
                await send(ws, "transcription.segment", speaker_id=label, text=word)
            seen.append(json.loads(await ws.recv())["type"])
            await send(ws, "transcription.done", text="Hi Hello")

        client = await self.local(
            peer,
            turn_detection=None,
            diarize=True,
            diarized_pause_ms=100,
            speaker_references={"Alex": b"\x00\xff"},
            languages=["fr-CA", "en"],
        )
        self.assertTrue(client.supports_diarization)
        results = []
        async with asyncio.timeout(5):
            async for event in client.transcribe_stream(microphone(stop)):
                if event.is_final:
                    results.append((event.speaker, event.text))
                    if len(results) == 2:
                        stop.set()
        self.assertEqual(results, [("Alex", "Hi"), ("2", "Hello")])
        self.assertEqual(seen[0]["speaker_references"], {"Alex": "AP8="})
        self.assertEqual(seen[0]["languages"], ["fr", "en"])
        self.assertNotIn("turn_detection", seen[0])
        self.assertEqual(seen[1], "input_audio.end")

    async def test_audio_backlog_and_fallback_rate(self):
        frames = []

        async def peer(ws):
            frames.append(await negotiate(ws))
            async for packet in ws:
                event = json.loads(packet)
                if event["type"] == "input_audio.end":
                    break
                frames.append(base64.b64decode(event["audio"]))
            await send(ws, "transcription.done", text="Final")

        async def samples():
            yield AudioChunk(bytes(12000), sample_rate=12000)

        client = await self.local(peer, turn_detection=None)
        async with asyncio.timeout(5):
            turns = [r async for r in client.transcribe_stream(samples())]
        self.assertEqual([r.text for r in turns], ["Final"])
        self.assertEqual(frames[0]["audio_format"]["sample_rate"], 16000)
        self.assertEqual(sum(map(len, frames[1:])), 16000)
        self.assertLessEqual(max(map(len, frames[1:])), 3200)

    async def test_refusal_and_incomplete_stream(self):
        async def refusal(ws):
            await send(ws, "session.created")
            await ws.recv()
            await send(ws, "error", error={"code": 3051, "message": self.key})

        async def closed(ws):
            await negotiate(ws)
            await ws.recv()
            await ws.close(code=1011)

        async def stalled(ws):
            await ws.wait_closed()

        for peer, code, retry in (
            (refusal, "3051", False),
            (closed, "1011", True),
            (stalled, None, True),
        ):
            client = await self.local(peer, handshake_timeout_s=0.5)
            async with asyncio.timeout(5):
                with self.assertRaises(STTError) as caught:
                    async for _ in client.transcribe_stream(microphone(asyncio.Event())):
                        self.fail("unexpected transcript")
            error = caught.exception
            self.assertEqual((error.code, error.retryable), (code, retry))
            self.assertNotIn(self.key, str(error))

    async def test_bad_file_responses_are_bounded_and_not_retryable(self):
        malformed = [
            b"bad JSON",
            [],
            None,
            "not an object",
            b"[" * 58000 + b"]" * 58000,
            {"text": 0},
            {"text": ["x" * 5000]},
            {"text": "Hi", "segments": 1},
        ]
        for item in (
            False,
            {"text": 2},
            {"text": "hi", "speaker_id": []},
            {"speaker_id": True},
            {"start": "0"},
            {"end": True},
            {"text": "hi", "end": 1e308},
        ):
            malformed.append({"text": "hi", "segments": [item]})
        for reply in malformed:
            async with http(reply) as (url, _):
                client = self.provider(
                    base_url=url.removesuffix("/v1"), diarize=True, turn_detection=None
                )
                with self.assertRaises(STTError) as caught:
                    await client.transcribe(AudioChunk(bytes(640)))
                self.assertFalse(caught.exception.retryable)
                self.assertLess(len(str(caught.exception)), 256)

    async def test_bad_events_close_the_socket(self):
        async def check(packet, diarize):
            async def peer(ws):
                await negotiate(ws)
                await ws.recv()
                await ws.send(packet)
                await ws.wait_closed()

            client = await self.local(peer, diarize=diarize, turn_detection=None)
            async with asyncio.timeout(4):
                with self.assertRaises(STTError) as caught:
                    async for _ in client.transcribe_stream(microphone(asyncio.Event())):
                        self.fail("malformed event was transcribed")
            self.assertFalse(caught.exception.retryable)
            self.assertLess(len(str(caught.exception)), 256)

        for packet in (
            "invalid",
            "[]",
            "[" * 58000 + "]" * 58000,
            '{"type":"transcription.text.delta","text":42}',
            '{"type":"transcription.done","text":[]}',
            json.dumps({"type": "error", "error": {"message": "m" * 5000, "code": ["x" * 5000]}}),
        ):
            await check(packet, False)
        for segment in (
            {"text": 5},
            {"text": " ", "speaker_id": []},
            {"text": "Hi", "speaker_id": True},
        ):
            await check(json.dumps(dict(type="transcription.segment", **segment)), True)

    async def test_final_timeout(self):
        async def stalled(ws):
            await negotiate(ws)
            async for message in ws:
                if json.loads(message)["type"] == "input_audio.end":
                    await ws.wait_closed()
                    return

        client = await self.local(stalled, final_timeout_s=0.1)
        async with asyncio.timeout(4):
            with self.assertRaises(STTError) as caught:
                async for _ in client.transcribe_stream(microphone()):
                    self.fail("no final expected")
        self.assertTrue(caught.exception.retryable)

    async def test_upgrade_status_and_retry(self):
        async def unused(ws):
            self.fail("refused upgrades cannot open a session")

        for status in (401, 403, 429, 503):

            async def reject(ws, request, status=status):
                return ws.respond(status, self.key)

            server = await self.enterAsyncContext(
                websockets.serve(unused, "127.0.0.1", 0, process_request=reject)
            )
            client = self.provider(
                realtime_url=f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}"
            )
            with self.assertRaises(STTError) as caught:
                async for _ in client.transcribe_stream(microphone()):
                    self.fail("upgrade rejected")
            self.assertEqual(caught.exception.status_code, status)
            self.assertEqual(caught.exception.retryable, status in {429, 503})
            self.assertNotIn(self.key, str(caught.exception))
