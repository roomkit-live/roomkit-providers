"""MAI transcription on a local WebSocket, without a Foundry subscription."""

import asyncio
import base64
import json
import secrets
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, AudioFrame
from roomkit_providers.stt import STTError
from roomkit_providers.stt.azure_mai import AzureMAISTTConfig, AzureMAISTTProvider

PREFIX = "conversation.item.input_audio_transcription."


async def accept(ws):
    await ws.send('{"type":"session.created"}')
    message = json.loads(await ws.recv())
    await ws.send('{"type":"session.updated"}')
    return message["session"]["audio"]["input"]


async def finish(ws, text="Hello!"):
    await ws.send(json.dumps({"type": PREFIX + "completed", "transcript": text}))
    await ws.wait_closed()


async def read_audio(ws):
    blocks = []
    while True:
        message = json.loads(await ws.recv())
        if message["type"] == "input_audio_buffer.commit":
            return blocks
        if message["type"] != "input_audio_buffer.append":
            raise AssertionError("unexpected audio command")
        blocks.append(base64.b64decode(message["audio"], validate=True))


class AzureMaiSpeech(IsolatedAsyncioTestCase):
    def setUp(self):
        self.key = secrets.token_hex(16)

    def provider(self, endpoint, **settings):
        client = AzureMAISTTProvider(
            AzureMAISTTConfig(endpoint=endpoint, api_key=self.key, **settings)
        )
        self.addAsyncCleanup(client.close)
        return client

    async def local(self, peer, **settings):
        server = await self.enterAsyncContext(websockets.serve(peer, "127.0.0.1", 0))
        return self.provider(f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}", **settings)

    def test_settings_and_credentials(self):
        self.assertEqual(len(AzureMAISTTConfig.supported_languages()), 57)
        endpoint = "https://test.services.ai.azure.com"
        cfg = AzureMAISTTConfig(endpoint=endpoint, api_key=self.key)
        self.assertNotIn(self.key, repr(cfg))
        self.assertNotIn(self.key, cfg.model_dump_json())
        self.assertNotIn(endpoint, repr(cfg))
        for invalid in (
            "ws://example.com",
            "https://user:pass@example.com",
            "https://example.com/foo",
            "file:///local",
        ):
            with self.subTest(endpoint=invalid), self.assertRaises(ValueError):
                self.provider(invalid)
        for invalid in (
            dict(deployment=" "),
            dict(language="x"),
            dict(final_timeout_s=0),
            dict(unknown=True),
        ):
            with self.subTest(setting=invalid), self.assertRaises(ValueError):
                self.provider(endpoint, **invalid)

    async def test_handshake_rate_and_overrides(self):
        sessions = []

        async def peer(ws):
            settings = await accept(ws)
            sessions.append(
                (ws.request.path, ws.request.headers["api-key"], settings, await read_audio(ws))
            )
            await finish(ws)

        client = await self.local(peer)
        self.assertTrue(client.supports_streaming)
        self.assertFalse(client.supports_speech_end)
        self.assertFalse(client.keeps_stream_across_turns)
        self.assertTrue(client.supports_language_override)
        original = bytes(9600)
        await client.transcribe(AudioChunk(original, sample_rate=24000), language="fr-CA")
        await client.transcribe(AudioFrame(data=bytes(19200), sample_rate=48000, channels=2))
        path, header, first, blocks = sessions[0]
        self.assertEqual(path, "/mai/v1/realtime?intent=transcription")
        self.assertEqual(header, self.key)
        self.assertEqual(
            first["transcription"], {"model": "MAI-Transcribe-2-Streaming", "language": "fr"}
        )
        self.assertIsNone(first["turn_detection"])
        self.assertIsNone(first["noise_reduction"])
        self.assertEqual(first["format"], {"type": "audio/pcm", "rate": 24000})
        self.assertEqual(blocks, [original[:4800], original[4800:]])
        _, _, second, blocks = sessions[1]
        self.assertNotIn("language", second["transcription"])
        self.assertEqual(second["format"]["rate"], 16000)
        self.assertEqual(blocks, [bytes(3200)])

    async def test_nothing_to_send_does_not_connect(self):
        client = self.provider("http://127.0.0.1:1")
        self.assertEqual((await client.transcribe(AudioChunk(b""))).text, "")
        for audio in (
            AudioChunk(b"x"),
            AudioChunk(bytes(2), format="mp3"),
            AudioContent(url="https://example.com/clip.wav"),
        ):
            with self.assertRaises(ValueError):
                await client.transcribe(audio)
        with self.assertRaises(ValueError):
            await client.transcribe(AudioChunk(bytes(8)), language="invalid")

    async def test_revision_while_speaking_and_microphone_failure_after_final(self):
        partial = asyncio.Event()

        async def peer(ws):
            await accept(ws)
            await ws.recv()
            for kind, text in [
                ("delta", "Hello"),
                ("intermediate", " world"),
                ("intermediate", " world"),
                ("intermediate", " there"),
            ]:
                await ws.send(json.dumps({"type": PREFIX + kind, kind: text}))
            await read_audio(ws)
            await finish(ws, "Hello there!")

        async def mic():
            yield AudioChunk(bytes(3200))
            await asyncio.wait_for(partial.wait(), 2)
            raise RuntimeError("microphone unplugged")

        client = await self.local(peer)
        events = []
        with self.assertRaisesRegex(RuntimeError, "microphone unplugged"):
            async for result in client.transcribe_stream(mic()):
                events.append((result.text, result.is_final))
                if result.text == "Hello there":
                    partial.set()
        self.assertEqual(
            events, [("Hello world", False), ("Hello there", False), ("Hello there!", True)]
        )

    async def test_server_errors_have_codes_without_private_text(self):
        async def peer(ws):
            await accept(ws)
            await read_audio(ws)
            await ws.send(
                json.dumps(
                    {
                        "type": PREFIX + "failed",
                        "error": {
                            "code": "rate_limit_exceeded",
                            "type": "server_error",
                            "message": "private response",
                        },
                    }
                )
            )
            await ws.wait_closed()

        client = await self.local(peer)
        with self.assertRaises(STTError) as error:
            await client.transcribe(AudioChunk(bytes(8)))
        self.assertEqual(error.exception.code, "rate_limit_exceeded")
        self.assertEqual(error.exception.error_type, "server_error")
        self.assertTrue(error.exception.retryable)
        self.assertNotIn("private response", str(error.exception))

    async def test_only_the_service_can_finalize(self):
        for code, retryable in [(1000, True), (1008, False), (1011, True), (1013, True)]:

            async def peer(ws, close_code=code):
                await accept(ws)
                await read_audio(ws)
                await ws.send(
                    json.dumps({"type": PREFIX + "intermediate", "intermediate": "unfinished"})
                )
                await ws.close(close_code, "private reason")

            client = await self.local(peer)
            with self.subTest(code=code), self.assertRaises(STTError) as err:
                await client.transcribe(AudioChunk(bytes(8)))
            self.assertEqual(err.exception.code, str(code))
            self.assertEqual(err.exception.retryable, retryable)
            self.assertNotIn("private reason", str(err.exception))

    async def test_close_releases_a_microphone_waiting_for_its_first_chunk(self):
        ready = asyncio.Event()

        async def mic():
            ready.set()
            await asyncio.Event().wait()
            yield AudioChunk(bytes(32))

        client = self.provider("http://127.0.0.1:1")
        async with asyncio.timeout(2):
            task = asyncio.create_task(anext(client.transcribe_stream(mic())))
            await ready.wait()
            await client.close()
            with self.assertRaises(STTError):
                await task
