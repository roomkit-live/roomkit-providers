"""Qwen Audio recognition, synthesis and voice cloning against local peers."""

import asyncio
import json
import secrets
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import IsolatedAsyncioTestCase

import test_remote_tts
import websockets
from roomkit.models import AudioContent
from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioChunk
from roomkit_providers.stt import STTError
from roomkit_providers.stt.qwen_audio import QwenAudioSTTConfig, QwenAudioSTTProvider
from roomkit_providers.tts.qwen_audio import QwenAudioTTSConfig, QwenAudioTTSProvider
from roomkit_providers.tts.qwen_audio_library import QwenVoiceLibrary, QwenVoiceLibraryConfig

VOICE = "qwen-audio-4-tts-anna-0f1e"
WAV = b"RIFF\0\0\0\0WAVE"


class Task:
    """The service's side of one task."""

    def __init__(self, ws):
        self.ws = ws

    async def start(self):
        command = json.loads(await self.ws.recv())
        self.id = command["header"]["task_id"]
        await self.event("task-started")
        return command["payload"]

    async def event(self, event, payload=None, **header):
        header = {"task_id": self.id, "event": event, **header}
        await self.ws.send(json.dumps({"header": header, "payload": payload or {}}))

    async def input(self):
        """The audio or the text sent up to the end of the task."""
        received = []
        while True:
            message = await self.ws.recv()
            if isinstance(message, bytes):
                received.append(message)
                continue
            command = json.loads(message)
            if command["header"]["action"] == "finish-task":
                return received
            received.append(command["payload"]["input"]["text"])


class Streams(IsolatedAsyncioTestCase):
    def setUp(self):
        self.key = secrets.token_hex(16)

    async def local(self, peer):
        async def checked(ws):
            self.assertEqual(ws.request.path, "/api-ws/v1/inference")
            self.assertEqual(ws.request.headers["Authorization"], f"Bearer {self.key}")
            await peer(ws)

        server = await self.enterAsyncContext(websockets.serve(checked, "127.0.0.1", 0))
        return f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}"

    async def recognizer(self, peer, **settings):
        config = QwenAudioSTTConfig(api_key=self.key, base_url=await self.local(peer), **settings)
        client = QwenAudioSTTProvider(config)
        self.addAsyncCleanup(client.close)
        return client

    async def synthesizer(self, peer, **settings):
        config = QwenAudioTTSConfig(api_key=self.key, base_url=await self.local(peer), **settings)
        client = QwenAudioTTSProvider(config)
        self.addAsyncCleanup(client.close)
        return client

    def test_settings(self):
        for own in (QwenAudioSTTConfig, QwenAudioTTSConfig):
            config = own(api_key=self.key)
            self.assertNotIn(self.key, config.model_dump_json())
            self.assertNotIn(self.key, repr(config))
        private = QwenAudioSTTConfig(
            api_key=self.key, context="private", vocabulary={"private": 50}
        )
        self.assertNotIn("private", repr(private))
        for bad in (
            dict(vocabulary={"RoomKit": 6}),
            dict(vocabulary={" ": 1}),
            dict(vocabulary={str(n): 50 for n in range(51)}),
            dict(context="x" * 401),
            dict(max_sentence_silence_ms=199),
            dict(speech_noise_threshold=float("nan")),
            dict(diarize=True, remove_disfluencies=True),
            dict(region="x/y"),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                QwenAudioSTTConfig(api_key=self.key, **bad)
        with self.assertRaises(RuntimeError):
            QwenAudioSTTProvider(QwenAudioSTTConfig(api_key=self.key, language_hints=["french"]))
        for bad in (
            dict(voice=" "),
            dict(language="fr_CA"),
            dict(instructions="x" * 101),
            dict(sample_rate=12000),
            dict(speed=2.1),
            dict(pitch=float("nan")),
            dict(volume=101),
            dict(speech_mode="fast"),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                QwenAudioTTSConfig(api_key=self.key, **bad)

    async def test_a_microphone_yields_sentences_and_speakers(self):
        jobs = []

        async def peer(ws):
            task = Task(ws)
            jobs.append(await task.start())
            self.assertEqual(b"".join(await task.input()), bytes(3200))
            for sentence in (
                {"sentence_begin": True, "text": ""},
                {"text": "Hel"},
                {"text": "Hello.", "sentence_end": True, "language": "en", "speaker_id": "1"},
            ):
                await task.event("result-generated", {"output": {"sentence": sentence}})
            await task.event("task-finished")

        client = await self.recognizer(
            peer, vocabulary={"RoomKit": 5}, context="A call.", diarize=True
        )
        self.assertTrue(client.supports_streaming and client.supports_speech_end)
        self.assertTrue(client.keeps_stream_across_turns and client.supports_diarization)
        self.assertEqual(client.name, "QwenAudioSTT")

        async def mic():
            for _ in range(5):
                yield AudioChunk(bytes(640))

        results = [r async for r in client.transcribe_stream(mic(), language="en-US")]
        self.assertEqual([r.text for r in results], ["", "Hel", "Hello."])
        self.assertTrue(results[0].is_speech_start)
        self.assertTrue(results[2].is_final and results[2].is_speech_end)
        self.assertEqual(results[2].segments[0].speaker, "1")
        parameters = jobs[0]["parameters"]
        self.assertEqual(jobs[0]["model"], "qwen-audio-4-asr-streaming")
        self.assertEqual(parameters["language_hints"], ["en"])
        self.assertEqual(parameters["vocabulary"], {"RoomKit": 5})
        self.assertIs(parameters["heartbeat"], True)
        self.assertEqual(jobs[0]["input"]["context"][0]["content"][0]["text"], "A call.")

    async def test_a_refusal_keeps_only_its_code(self):
        async def peer(ws):
            task = Task(ws)
            await task.start()
            await task.input()
            await task.event(
                "task-failed", error_code="Throttling.RateQuota", error_message="private words"
            )

        async def mic():
            yield AudioChunk(bytes(3200))

        client = await self.recognizer(peer)
        with self.assertRaises(STTError) as failure:
            _ = [result async for result in client.transcribe_stream(mic())]
        self.assertEqual(failure.exception.code, "Throttling.RateQuota")
        self.assertEqual(failure.exception.provider, "QwenAudioSTT")
        self.assertTrue(failure.exception.retryable)
        self.assertNotIn("private", str(failure.exception))

        voice = await self.synthesizer(peer)
        with self.assertRaises(ProviderError) as failure:
            await voice.synthesize("Hello.")
        self.assertEqual(failure.exception.provider, "QwenAudioTTS")
        self.assertTrue(failure.exception.retryable)
        self.assertIn("Throttling.RateQuota", str(failure.exception))
        self.assertNotIn("private", str(failure.exception))

    async def test_a_voice_speaks_before_the_text_ends(self):
        heard = asyncio.Event()
        jobs = []

        async def peer(ws):
            task = Task(ws)
            jobs.append(await task.start())
            first = json.loads(await ws.recv())
            self.assertEqual(first["payload"]["input"]["text"], "Bonjour")
            await ws.send(b"\1\0")
            self.assertEqual(await task.input(), [" Anna."])
            await ws.send(b"\2\0")
            await task.event("task-finished")
            # A second reply reuses the socket.
            await task.start()
            self.assertEqual(await task.input(), ["Encore."])
            await ws.send(b"\3\0")
            await task.event("task-finished")
            await ws.wait_closed()

        async def words():
            yield "Bonjour"
            await asyncio.wait_for(heard.wait(), 5)
            yield " Anna."

        client = await self.synthesizer(
            peer, language="fr", instructions="Warm", sample_rate=16000, speed=1.5
        )
        self.assertTrue(client.supports_streaming_input)
        self.assertEqual(client.default_voice, "longanhuan_v4")
        sound = b""
        async for chunk in client.synthesize_stream_input(words(), voice=VOICE):
            self.assertEqual(chunk.sample_rate, 16000)
            sound += chunk.data
            heard.set()
        self.assertEqual(sound, b"\1\0\2\0")
        clip = await client.synthesize("Encore.")
        self.assertEqual(clip.mime_type, "audio/wav")
        parameters = jobs[0]["parameters"]
        self.assertEqual(parameters["voice"], VOICE)
        self.assertEqual(parameters["language_hints"], ["fr"])
        self.assertEqual(parameters["instruction"], "Warm")
        self.assertEqual((parameters["rate"], parameters["sample_rate"]), (1.5, 16000))


class Services(IsolatedAsyncioTestCase):
    setUp = test_remote_tts.Service.setUp

    def library(self, **settings):
        config = QwenVoiceLibraryConfig(api_key=self.key, base_url=self.url, **settings)
        self.assertNotIn(self.key, repr(config))
        self.assertNotIn(self.key, config.model_dump_json())
        return QwenVoiceLibrary(config)

    def answer(self, status=200, **body):
        self.replies.append((status, json.dumps(body).encode()))

    def asked(self, index=-1):
        path, headers, body = self.requests[index]
        self.assertTrue(headers["Authorization"] == f"Bearer {self.key}")
        return path, json.loads(body)

    async def test_a_recording_names_its_speakers(self):
        turns = [
            {"sentence_id": 1, "speaker_id": 0, "text": "Hello.", "begin_time": 0},
            {"sentence_id": 2, "speaker_id": 1, "text": "Hi.", "begin_time": 900},
        ]
        config = QwenAudioSTTConfig(api_key=self.key, base_url=self.url, diarize=True)
        client = QwenAudioSTTProvider(config)
        self.addAsyncCleanup(client.close)
        address = "https://files.example/call.mp3"
        for audio, sent in (
            (AudioChunk(bytes(3200)), "data:audio/wav;base64,"),
            (AudioContent(url=address, mime_type="audio/mpeg"), address),
        ):
            self.answer(text="Hello. Hi.", sentences=turns)
            result = await client.transcribe(audio)
            self.assertEqual(result.text, "Hello. Hi.")
            self.assertEqual([s.speaker for s in result.segments], ["0", "1"])
            path, body = self.asked()
            self.assertEqual(path, "/api/v1/services/aigc/multimodal-generation/generation")
            source = body["input"]["messages"][-1]["content"][0]["input_audio"]["data"]
            self.assertTrue(source.startswith(sent))
            self.assertIs(body["parameters"]["diarization_enabled"], True)
        with self.assertRaises(ValueError):
            await client.transcribe(AudioChunk(b"x"))
        self.answer(403, code="AccessDenied", message="private words")
        with self.assertRaises(STTError) as failure:
            await client.transcribe(AudioChunk(bytes(320)))
        self.assertEqual(failure.exception.status_code, 403)
        self.assertEqual(failure.exception.code, "AccessDenied")
        self.assertFalse(failure.exception.retryable)
        self.assertNotIn("private", str(failure.exception))

    async def test_cloning_needs_declared_consent(self):
        with self.assertRaisesRegex(ValueError, "consent_established"):
            await self.library().replicate_voice(WAV, b"consent")
        library = self.library(consent_established=True)
        self.assertTrue(library.supports_replication)
        self.assertFalse(library.supports_design)
        for sample, options in (
            (b"text", {}),
            (WAV, dict(store=False)),
            (WAV, dict(name="Anna Paula")),
            (AudioContent(url="https://files.example/anna.wav"), {}),
        ):
            with self.subTest(options=options), self.assertRaises(ValueError):
                await library.replicate_voice(sample, b"consent", **options)
        self.assertFalse(self.requests)

        self.answer(output={"voice_id": VOICE})
        self.answer(output={"status": "OK", "target_model": "qwen-audio-4-tts"})
        with TemporaryDirectory() as folder:
            path = Path(folder) / "sample.wav"
            path.write_bytes(WAV)
            voice = await library.replicate_voice(path, b"private consent", name="anna")
        self.assertTrue(voice.stored)
        self.assertEqual((voice.voice.id, voice.voice.name), (VOICE, "anna"))
        self.assertEqual(voice.voice.attributes["status"], "OK")
        path, body = self.asked(0)
        self.assertEqual(path, "/api/v1/services/audio/tts/customization")
        self.assertEqual(
            body["input"],
            {
                "action": "create_voice",
                "target_model": "qwen-audio-4-tts",
                "prefix": "anna",
                "audio": "data:audio/wav;base64,UklGRgAAAABXQVZF",
            },
        )

    async def test_voices_are_found_listed_and_deleted(self):
        library = self.library()
        self.answer(output={"status": "OK", "target_model": "qwen-audio-4-live"})
        voice = await library.get_voice("qwen-audio-4-live-anna-0f1e")
        self.assertEqual(voice.voice.attributes["model"], "qwen-audio-4-live")
        self.answer(400, code="BadRequest.ResourceNotExist")
        self.assertIsNone(await library.get_voice("gone"))
        self.answer(output={})
        self.answer(400, code="BadRequest.VoiceNotFound")
        await library.delete_voice(VOICE)
        await library.delete_voice(VOICE)
        self.assertEqual(self.asked()[1]["input"], {"voice_id": VOICE, "action": "delete_voice"})
        self.answer(503, code="ServiceUnavailable", message="private words")
        with self.assertRaises(ProviderError) as failure:
            await library.delete_voice(VOICE)
        self.assertEqual(failure.exception.provider, "QwenVoiceLibrary")
        self.assertTrue(failure.exception.retryable)
        self.assertNotIn("private", str(failure.exception))

        speaker = QwenAudioTTSProvider(QwenAudioTTSConfig(api_key=self.key, base_url=self.url))
        self.assertEqual(len(speaker.available_voices()), 33)
        rows = [{"voice_id": VOICE, "target_model": "qwen-audio-4-tts", "status": "OK"}]
        self.answer(output={"voice_list": rows})
        self.assertEqual([v.id for v in await speaker.list_voices(query="anna")], [VOICE])
