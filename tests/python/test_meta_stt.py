"""Verify that the speech bridge preserves the Meta protocol on loopback."""

import asyncio
import base64
import io
import json
import secrets
import wave
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.models import AudioContent
from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers.stt import STTError
from roomkit_providers.stt.meta import MetaSttConfig, MetaSttProvider
from test_meta_providers import http


@asynccontextmanager
async def live(handler, **config):
    async with asyncio.timeout(6), websockets.serve(handler, "127.0.0.1", 0) as server:
        url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}"
        stt = MetaSttProvider(
            MetaSttConfig(api_key=secrets.token_hex(16), realtime_url=url, **config)
        )
        try:
            yield stt
        finally:
            await stt.close()


async def microphone():
    yield AudioChunk(b"\0\0")
    await asyncio.Event().wait()


class MetaSpeech(IsolatedAsyncioTestCase):
    def test_configuration_checks_headers_and_bias_before_connecting(self):
        self.assertIn("English", MetaSttConfig.supported_languages())
        key = secrets.token_hex(16)
        for invalid in ("", key + "…", key + " ", key + "\r\n"):
            with self.assertRaisesRegex(ValueError, "api_key") as caught:
                MetaSttConfig(api_key=invalid)
            self.assertNotIn(key, str(caught.exception))
        for hint in ("en", "english", "Unknown"):
            with self.assertRaisesRegex(ValueError, "language names"):
                MetaSttConfig(api_key=key, language_bias=[hint])
        cfg = MetaSttConfig(api_key=key, language_bias=["English"])
        self.assertNotIn(key, repr(cfg))
        self.assertNotIn(key, cfg.model_dump_json())

    async def test_upload_status_and_retry_policy(self):
        key = secrets.token_hex(16)
        detail = {"error": {"type": "service_error", "code": "busy", "message": key}}
        for status in (401, 403, 429, 503):
            with self.subTest(status=status):
                async with http((status, detail)) as (url, wire):
                    client = MetaSttProvider(MetaSttConfig(api_key=key, base_url=url))
                    with self.assertRaises(STTError) as failure:
                        await client.transcribe(AudioChunk(b"\0\0"))
                    await client.close()
                error = failure.exception
                self.assertIsInstance(error, ProviderError)
                self.assertFalse(error.before_request)
                self.assertEqual(error.provider, "MetaSTT")
                self.assertEqual(error.status_code, status)
                self.assertEqual(error.retryable, status in (429, 503))
                self.assertEqual((error.code, error.error_type), ("busy", "service_error"))
                self.assertNotIn(key, str(error))
                self.assertEqual(len(wire), 1)

    async def test_identifiers_cannot_repeat_the_key(self):
        key = secrets.token_hex(16)
        async with http((401, {"error": {"code": key, "type": "invalid_" + key}})) as (url, _):
            client = MetaSttProvider(MetaSttConfig(api_key=key, base_url=url))
            with self.assertRaises(STTError) as failure:
                await client.transcribe(AudioChunk(b"\0\0"))
            await client.close()
        error = failure.exception
        self.assertNotIn(key, str(error))
        self.assertIsNone(error.code)
        self.assertIsNone(error.error_type)

    async def test_frame_width_channels_and_inline_wav(self):
        samples = b"\0\x20" * 16
        buf = io.BytesIO()
        with wave.open(buf, "wb") as wav:
            wav.setparams((1, 2, 16000, 0, "NONE", "uncompressed"))
            wav.writeframes(samples)
        url = "data:audio/wav;base64," + base64.b64encode(buf.getvalue()).decode()
        clips = [
            AudioFrame(data=b"\x20" * 16, sample_width=1),
            AudioFrame(data=b"\0\x10\0\x30" * 16, channels=2),
            AudioFrame(data=b"\0\0\0\x20" * 16, sample_width=4),
            AudioContent(url=url, mime_type="audio/wav"),
        ]
        reply = {
            "transcript": "hello",
            "turns": [{"speaker": "speaker_A", "transcript": "hello", "startMs": 0, "endMs": 1}],
        }
        async with http(*[reply] * len(clips)) as (base, wire):
            client = MetaSttProvider(
                MetaSttConfig(api_key=secrets.token_hex(16), base_url=base, mode="DIARIZATION")
            )
            for clip in clips:
                result = await client.transcribe(clip)
                self.assertTrue(result.is_final)
                (segment,) = result.segments
                self.assertEqual((segment.speaker, segment.start_ms, segment.end_ms), ("A", 0, 1))
                body = wire[-1][1]
                with wave.open(io.BytesIO(body[body.index(b"RIFF") :]), "rb") as wav:
                    self.assertEqual(wav.getparams()[:4], (1, 2, 16000, 16))
                    self.assertEqual(wav.readframes(16), samples)
            with self.assertRaises(ValueError):
                await client.transcribe(AudioContent(url="https://example.invalid/a.wav"))
            with self.assertRaises(STTError):
                await client.transcribe(AudioContent(url="data:audio/ogg;base64,YQ=="))
            self.assertEqual(len(wire), len(clips))
            await client.close()

    async def test_malformed_success_does_not_invent_a_turn(self):
        bad = [b"<html>", b"[" * 20000, [], {"transcript": 0}, {"turns": 5}, {"turns": ["text"]}]
        bad.extend(
            {"turns": [turn]}
            for turn in (
                {"speaker": []},
                {"transcript": ["text"]},
                {"startMs": "0"},
                {"endMs": True},
            )
        )
        async with http(*bad, {"transcript": "no label"}) as (url, _):
            client = MetaSttProvider(
                MetaSttConfig(api_key=secrets.token_hex(16), base_url=url, mode="DIARIZATION")
            )
            for reply in bad:
                with self.subTest(reply=str(reply)[:60]), self.assertRaises(STTError):
                    await client.transcribe(AudioChunk(b"\0\0"))
            result = await client.transcribe(AudioChunk(b"\0\0"))
            self.assertIsNone(result.segments[0].speaker)
            await client.close()

    async def test_partial_final_and_microphone_failure(self):
        sent = bytearray()

        async def capture():
            for size in (1, 32, 767):
                yield AudioChunk(b"\0\x20" * size, sample_rate=8000)
            raise RuntimeError("microphone unplugged")

        async def recognize(ws):
            hello = json.loads(await ws.recv())
            self.assertEqual(hello["audioEncoding"], "PCM_24KHZ")
            await ws.send('{"sessionId":"one"}')
            while isinstance(part := await ws.recv(), bytes):
                sent.extend(part)
            self.assertEqual(json.loads(part), {"type": "endStream"})
            await ws.send('{"type":"transcript","transcript":" hel "}')
            await ws.send('{"type":"speechComplete","transcript":" hello "}')

        async with live(recognize) as client:
            stream = client.transcribe_stream(capture())
            partial = await anext(stream)
            self.assertEqual((partial.text, partial.is_final), ("hel", False))
            final = await anext(stream)
            self.assertEqual(
                (final.text, final.is_final, final.is_speech_end), ("hello", True, True)
            )
            with self.assertRaisesRegex(RuntimeError, "microphone unplugged"):
                await anext(stream)
        self.assertEqual(len(sent), 4800)

    async def test_rejection_and_invalid_frames(self):
        refusal = {
            "type": "error",
            "errorCode": "blocked",
            "errorType": "policy",
            "message": "private",
        }
        for handshake in (True, False):
            for frame in (
                refusal,
                dict(refusal, errorCode="x" * 5000, errorType=[]),
                [],
                "[" * 20000,
                {"type": "transcript", "transcript": 7},
            ):

                async def reject(ws, setup=handshake, event=frame):
                    await ws.recv()
                    if not setup:
                        await ws.send('{"sessionId":"one"}')
                        await ws.recv()
                    await ws.send(event if isinstance(event, str) else json.dumps(event))

                with self.subTest(handshake=handshake, frame=str(frame)[:50]):
                    async with live(reject) as client:
                        with self.assertRaises(STTError) as failure:
                            await anext(client.transcribe_stream(microphone()))
                    error = failure.exception
                    expected = ("blocked", "policy") if frame == refusal else (None, None)
                    self.assertEqual((error.code, error.error_type), expected)
                    self.assertNotIn("private", str(error))
                    self.assertLess(len(str(error)), 200)

    async def test_close_status_and_abrupt_disconnect(self):
        for code in (1008, 1011, 1013, None):

            async def disconnect(ws, status=code):
                await ws.recv()
                if status != 1008:
                    await ws.send('{"sessionId":"one"}')
                    await ws.recv()
                if status is None:
                    ws.transport.abort()
                else:
                    await ws.close(status, "private")

            with self.subTest(code=code):
                async with live(disconnect) as client:
                    with self.assertRaises(STTError) as failure:
                        await anext(client.transcribe_stream(microphone()))
                error = failure.exception
                self.assertEqual(error.code, str(code) if code else None)
                self.assertEqual(error.retryable, code != 1008)
                self.assertNotIn("private", str(error))

    async def test_empty_turn_cannot_label_the_next_speaker(self):
        async def recognize(ws):
            await ws.recv()
            await ws.send('{"sessionId":"one"}')
            await ws.recv()
            for event in [
                {"type": "speechStart", "turnId": 0, "audioProcessedMs": 10},
                {"type": "speaker", "label": "A"},
                {"type": "speechEnd", "turnId": 0, "audioProcessedMs": 20},
                {"type": "speechComplete", "turnId": 0, "transcript": " "},
                {"type": "speechStart", "turnId": 1, "audioProcessedMs": 30},
                {"type": "speechComplete", "transcript": "hello"},
                {"type": "speechStart", "turnId": 2, "audioProcessedMs": 40},
                {"type": "speaker", "label": 0},
                {"type": "speechEnd", "turnId": 2, "audioProcessedMs": 50},
                {"type": "speechComplete", "turnId": 2, "transcript": "there"},
            ]:
                await ws.send(json.dumps(event))

        async with live(recognize, mode="DIARIZATION") as client:
            finals = [
                event async for event in client.transcribe_stream(microphone()) if event.is_final
            ]
        self.assertEqual(
            [(s.speaker, s.text, s.start_ms, s.end_ms) for event in finals for s in event.segments],
            [(None, "hello", 30, None), ("0", "there", 40, 50)],
        )

    async def test_push_to_talk_paces_backlog_and_drains_one_final(self):
        pcm = b"\x01\0" * (24000 * 4)
        received = bytearray()

        async def audio():
            yield AudioChunk(data=pcm, sample_rate=24000, is_final=True)

        async def recognize(ws):
            hello = json.loads(await ws.recv())
            self.assertEqual(hello["mode"], "PUSH_TO_TALK")
            await ws.send('{"sessionId":"one"}')
            while isinstance(part := await ws.recv(), bytes):
                received.extend(part)
            self.assertEqual(json.loads(part), {"type": "endStream"})
            await ws.send('{"type":"transcript","transcript":"done","final":true}')

        async with live(recognize, mode="PUSH_TO_TALK") as client:
            self.assertFalse(client.keeps_stream_across_turns)
            clock = asyncio.get_running_loop().time
            start = clock()
            results = [event async for event in client.transcribe_stream(audio())]
            # The first three seconds may burst. The remainder runs at up to 2x.
            self.assertGreaterEqual(clock() - start, 0.49)
            self.assertEqual(received, pcm)
            self.assertEqual([(r.text, r.is_final) for r in results], [("done", True)])

    async def test_empty_input_never_dials(self):
        connected = asyncio.Event()

        async def accept(ws):
            connected.set()

        async def empty():
            yield AudioChunk(b"", is_final=True)

        async with live(accept) as client:
            self.assertEqual([item async for item in client.transcribe_stream(empty())], [])
        self.assertFalse(connected.is_set())
