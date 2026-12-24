"""Exercise the two Gemini transcription APIs without credentials."""

import asyncio
import base64
import json
import tempfile
from pathlib import Path
from unittest import IsolatedAsyncioTestCase

import websockets
from fake_endpoint import Fake, Whole
from roomkit.voice import AudioChunk
from roomkit_providers.stt import STTError
from roomkit_providers.stt.gemini import (
    GeminiSTTConfig,
    GeminiSTTProvider,
    GeminiTranscribeConfig,
    GeminiTranscribeProvider,
)


class Live(IsolatedAsyncioTestCase):
    async def test_recognizer_flushes_and_drains_late_words(self):
        requests = []

        async def peer(ws):
            requests.append(json.loads(await ws.recv())["setup"])
            await ws.send(b'{"setupComplete":{}}')
            requests.append(json.loads(await ws.recv())["realtimeInput"])
            await ws.send('{"serverContent":{"interimInputTranscription":{"text":"Bon"}}}')
            requests.append(json.loads(await ws.recv())["realtimeInput"])
            await ws.send(
                b'{"serverContent":{"inputTranscription":{"text":"Bonjour"},"generationComplete":true}}'
            )
            await ws.wait_closed()

        async def mic():
            yield AudioChunk(bytes(320))

        async with websockets.serve(peer, "127.0.0.1", 0) as listener:
            port = listener.sockets[0].getsockname()[1]
            client = GeminiTranscribeProvider(
                GeminiTranscribeConfig(
                    api_key="fixture",
                    base_url=f"ws://127.0.0.1:{port}",
                    language_codes=["en"],
                    model="gemini-transcribe-live-1",
                )
            )
            self.addAsyncCleanup(client.close)
            async with asyncio.timeout(4):
                results = [
                    (r.text, r.is_final)
                    async for r in client.transcribe_stream(mic(), language="fr-CA")
                ]
        self.assertEqual(results, [("Bon", False), ("Bonjour", True)])
        self.assertEqual(requests[0]["inputAudioTranscription"]["languageCodes"], ["fr-CA"])
        self.assertTrue(requests[2]["audioStreamEnd"])

    async def test_smart_revisions_replace_previous_finals(self):
        async def peer(ws):
            await ws.recv()
            await ws.send('{"setupComplete":{}}')
            await ws.recv()
            await ws.recv()
            await ws.send('{"serverContent":{"inputTranscription":{"text":"Good"}}}')
            await ws.send(
                '{"serverContent":{"inputTranscription":{"text":"Good morning"},'
                '"turnComplete":true}}'
            )
            await ws.wait_closed()

        async with websockets.serve(peer, "127.0.0.1", 0) as listener:
            port = listener.sockets[0].getsockname()[1]
            client = GeminiTranscribeProvider(
                GeminiTranscribeConfig(
                    api_key="fixture", base_url=f"ws://127.0.0.1:{port}", mode="smart"
                )
            )
            self.addAsyncCleanup(client.close)
            async with asyncio.timeout(4):
                result = await client.transcribe(AudioChunk(bytes(320)))
            self.assertEqual(result.text, "Good morning")

    async def test_live_error_preserves_status_without_message(self):
        async def peer(ws):
            await ws.recv()
            await ws.send('{"error":{"code":429,"message":"private text"}}')

        async with websockets.serve(peer, "127.0.0.1", 0) as listener:
            port = listener.sockets[0].getsockname()[1]
            client = GeminiTranscribeProvider(
                GeminiTranscribeConfig(api_key="fixture", base_url=f"ws://127.0.0.1:{port}")
            )
            self.addAsyncCleanup(client.close)
            with self.assertRaises(STTError) as failure:
                await client.transcribe(AudioChunk(bytes(320)))
            self.assertEqual(failure.exception.status_code, 429)
            self.assertTrue(failure.exception.retryable)
            self.assertNotIn("private", str(failure.exception))


def reply(value):
    return Whole(200, {"Content-Type": "application/json"}, json.dumps(value).encode())


class Recordings(IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.fake = await self.enterAsyncContext(Fake())
        self.host = f"http://127.0.0.1:{self.fake.port}"
        self.path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "speech sample.flac"

    def client(self, **options):
        provider = GeminiSTTProvider(
            GeminiSTTConfig(api_key="fixture", base_url=self.host + "/v1beta", **options)
        )
        self.addAsyncCleanup(provider.close)
        return provider

    def test_model_dependent_languages_and_configuration(self):
        for cls in (GeminiSTTConfig, GeminiTranscribeConfig):
            self.assertEqual(cls.supported_languages(), frozenset())
            cfg = cls(api_key="fixture")
            self.assertNotIn("fixture", repr(cfg))
            self.assertNotIn("fixture", cfg.model_dump_json())
        for opts in (
            {"mode": "smart"},
            {"word_timestamps": False},
            {"prompt": "test"},
            {"diarize": False, "speaker_segments": True},
            {"custom_vocabulary": ["RoomKit"]},
        ):
            with self.assertRaises(ValueError):
                GeminiSTTConfig(api_key="fixture", model="gemini-transcribe-1", **opts)

    async def test_prompted_transcript_receives_pcm_as_wav(self):
        self.fake.answer(
            reply(
                {
                    "steps": [
                        {
                            "content": [
                                {
                                    "text": json.dumps(
                                        {
                                            "language": "fr",
                                            "segments": [
                                                {
                                                    "text": "Bonjour",
                                                    "speaker": "Speaker 2",
                                                    "start": "00:01",
                                                    "end": "00:02",
                                                }
                                            ],
                                        }
                                    )
                                }
                            ]
                        }
                    ]
                }
            )
        )
        provider = self.client(speaker_segments=True, language="fr", custom_vocabulary=["RoomKit"])
        result = await provider.transcribe(AudioChunk(bytes(320), sample_rate=24000))
        self.assertEqual((result.text, result.language), ("Bonjour", "fr"))
        self.assertEqual(result.segments[0].start_ms, 1000)
        seen = self.fake.seen[0]
        self.assertEqual(seen.target, "/v1beta/interactions")
        self.assertEqual(seen.headers["x-goog-api-key"], "fixture")
        request = json.loads(seen.body)
        part, prompt = request["input"]
        self.assertIn("RoomKit", prompt["text"])
        wav = base64.b64decode(part["data"])
        self.assertTrue(wav.startswith(b"RIFF"))
        self.assertEqual(int.from_bytes(wav[24:28], "little"), 24000)
        self.assertEqual(wav[44:], bytes(320))

    async def test_word_annotations_keep_subsecond_speaker_turns(self):
        annotations = [
            {
                "type": "word_info",
                "text": word,
                "speaker": speaker,
                "start_offset": start,
                "end_offset": end,
            }
            for speaker, word, start, end in [
                ("B", "Thank", "0.1s", "0.4s"),
                ("B", "you", "0.4s", "0.8s"),
                ("A", "Welcome", "0.3s", "1.3s"),
            ]
        ]
        self.fake.answer(reply({"outputs": [{"annotations": annotations}]}))
        transcript = await self.client(
            model="gemini-transcribe-1", language="en"
        ).transcribe_recording("data:audio/ogg;base64,YWJj")
        self.assertEqual(transcript.language, "en")
        self.assertEqual([s.text for s in transcript.segments], ["Thank you", "Welcome"])
        self.assertEqual([s.start_ms for s in transcript.speaker_segments()], [100, 800])
        self.assertEqual(transcript.words[-1].speaker, "Speaker 2")
        request = json.loads(self.fake.seen[0].body)
        cfg = request["generation_config"]["transcription_config"]
        self.assertEqual(cfg["mode"]["timestamp_granularities"], ["word"])
        self.assertEqual(cfg["mode"]["diarization_mode"], "speaker")
        self.assertEqual(cfg["language_codes"], ["en"])

    async def test_inline_path_and_smart_mode(self):
        self.fake.answer(reply({"output_text": "Nice!"}))
        self.path.write_bytes(b"sample")
        transcript = await self.client(
            model="gemini-3.5-transcribe", mode="smart", word_timestamps=False, diarize=False
        ).transcribe_recording(self.path.as_uri())
        self.assertEqual(transcript.plain_text, "Nice!")
        body = json.loads(self.fake.seen[0].body)
        self.assertEqual(body["input"][0]["mime_type"], "audio/flac")
        self.assertEqual(body["generation_config"]["transcription_config"]["mode"], "smart")

    async def test_upload_deleted_after_success_and_failure(self):
        self.path.write_bytes(bytes(300000))
        provider = self.client(model="gemini-transcribe-1", max_inline_bytes=12)
        uri = "https://generativelanguage.googleapis.com/v1beta/files/example"
        for ok in (True, False):
            self.fake.answer(
                Whole(200, {"x-goog-upload-url": self.host + "/upload/session"}, b""),
                reply({"file": {"name": "files/example", "uri": uri}}),
                reply({"output_text": "Done"}) if ok else Whole(503, {}, b"private text"),
                reply({}),
            )
            if ok:
                transcript = await provider.transcribe_recording(self.path)
                self.assertEqual(transcript.plain_text, "Done")
            else:
                with self.assertRaises(STTError) as failure:
                    await provider.transcribe_recording(self.path)
                self.assertTrue(failure.exception.retryable)
                self.assertEqual(failure.exception.status_code, 503)
                self.assertNotIn("private", str(failure.exception))
            start, upload, interaction, delete = self.fake.seen
            self.assertEqual(start.target, "/upload/v1beta/files")
            self.assertEqual(upload.body, bytes(300000))
            self.assertEqual(json.loads(interaction.body)["input"][0]["uri"], uri)
            self.assertEqual((delete.method, delete.target), ("DELETE", "/v1beta/files/example"))

    async def test_no_upload_to_another_origin(self):
        self.path.write_bytes(b"sample")
        async with Fake() as other:
            self.fake.answer(
                Whole(200, {"x-goog-upload-url": f"http://127.0.0.1:{other.port}/upload"}, b"")
            )
            with self.assertRaises(STTError):
                await self.client(max_inline_bytes=1).transcribe_recording(self.path)
            self.assertEqual(other.seen, [])

    async def test_reject_untrusted_sources_before_network(self):
        provider = self.client()
        with self.assertRaises(FileNotFoundError):
            await provider.transcribe_recording(self.path)
        for source in (
            "file://other/audio.wav",
            "https://external.invalid/a.ogg",
            "data:image/png;base64,YWJj",
            AudioChunk(b"x"),
        ):
            with self.assertRaises(ValueError):
                await provider.transcribe_recording(source)
        self.assertEqual(self.fake.seen, [])

    async def test_unfinished_interaction_and_invalid_json(self):
        self.fake.answer(reply({"status": "in_progress"}), reply({"output_text": "private words"}))
        for _ in range(2):
            with self.assertRaises(STTError) as failure:
                await self.client().transcribe(AudioChunk(bytes(64)))
            self.assertFalse(failure.exception.retryable)
            self.assertNotIn("private", str(failure.exception))
