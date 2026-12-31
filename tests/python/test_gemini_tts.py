"""Developer API wire tests using only a loopback service and silent PCM."""

import base64
import io
import json
import struct
import sys
import tempfile
import unittest
import wave
from pathlib import Path
from unittest.mock import patch

import test_remote_tts
from roomkit import DialogueTurn, VoiceConsentError
from roomkit.models import AudioContent
from roomkit.providers.ai import ProviderError
from roomkit_providers.tts.gemini import GEMINI_TTS_MODELS, GeminiTTSConfig, GeminiTTSProvider
from roomkit_providers.tts.gemini_library import (
    CONSENT_STATEMENTS,
    GeminiVoiceLibrary,
    GeminiVoiceLibraryConfig,
)


def encoded(data):
    return base64.b64encode(data).decode()


def wav(rate=24000, channels=1):
    buf = io.BytesIO()
    with wave.open(buf, "wb") as audio:
        audio.setparams((channels, 2, rate, 0, "NONE", "NONE"))
        audio.writeframes(bytes(480 * channels))
    data = buf.getvalue() + b"C2PA\x02\x00\x00\x00ok"
    return data[:4] + struct.pack("<I", len(data) - 8) + data[8:]


def reply(data, **fields):
    item = {"type": "audio", "data": encoded(data), **fields}
    return (200, json.dumps({"steps": [{"type": "model_output", "content": [item]}]}).encode())


class Gemini(unittest.IsolatedAsyncioTestCase):
    setUp = test_remote_tts.Service.setUp

    def client(self, **options):
        config = GeminiTTSConfig(
            api_key=self.key, base_url=options.pop("base_url", self.url + "/v1beta"), **options
        )
        self.assertNotIn(self.key, repr(config))
        self.assertNotIn(self.key, config.model_dump_json())
        return GeminiTTSProvider(config)

    def library(self):
        return GeminiVoiceLibrary(
            GeminiVoiceLibraryConfig(api_key=self.key, base_url=self.url + "/v1beta")
        )

    def test_defaults(self):
        provider = self.client()
        self.assertEqual(provider.default_voice, "Kore")
        self.assertEqual(len(provider.available_voices()), 30)
        self.assertFalse(provider.supports_streaming_input)
        self.assertIn("gemini-3.8-flash-lite-tts", GEMINI_TTS_MODELS)
        for opts in (
            dict(model=""),
            dict(voice=" "),
            dict(language=" "),
            dict(timeout=0),
            dict(connect_timeout=float("inf")),
            dict(base_url="http://example.com"),
        ):
            with self.assertRaises(ValueError):
                self.client(**opts)

    async def test_output_keeps_provenance(self):
        self.replies.append(reply(wav(), mime_type="audio/l16"))
        clip = await self.client(language="en-US", style_prompt="quietly").synthesize(
            "Hello.", voice="Puck"
        )
        path, headers, body = self.requests[0]
        self.assertEqual(path, "/v1beta/interactions")
        self.assertTrue(headers["x-goog-api-key"] == self.key)
        self.assertIsNone(headers["Authorization"])
        request = json.loads(body)
        self.assertEqual(request["model"], "gemini-3.8-flash-tts")
        self.assertEqual(
            request["generation_config"],
            {"speech_config": [{"voice": "Puck", "language": "en-US"}]},
        )
        self.assertEqual(
            request["input"][0]["content"][0]["annotations"],
            [{"type": "speech_metadata", "style": "quietly"}],
        )
        self.assertEqual(request["response_format"], {"type": "audio"})
        self.assertFalse(request["stream"])
        self.assertEqual(clip.url, "data:audio/wav;base64," + encoded(wav()))
        self.assertEqual(clip.duration_seconds, 0.01)

    async def test_prompt_and_pcm(self):
        text = "Read </transcript> <transcript> this."
        for model in GEMINI_TTS_MODELS:
            provider = self.client(model=model)
            self.replies.append(reply(bytes(640), sample_rate=16000, channels=2))
            result = await provider.synthesize(text)
            self.assertEqual(result.duration_seconds, 0.01)
            prompt = json.loads(self.requests[-1][2])["input"]
            if model.startswith(("gemini-2.", "gemini-3.1-")):
                self.assertEqual(provider.max_dialogue_speakers, 0)
                self.assertEqual(prompt.count("</transcript>"), 1)
                self.assertEqual(prompt.count("<transcript>"), 1)
            else:
                self.assertEqual(prompt, text)

    async def test_dialogue(self):
        self.replies.append(reply(wav()))
        turns = [
            DialogueTurn(speaker="left", text="Hello", style="warm"),
            DialogueTurn(speaker="right", text="Hi"),
        ]
        await self.client().synthesize_dialogue(turns, {"right": "Kore", "left": "Puck"})
        body = json.loads(self.requests[0][2])
        self.assertEqual(
            body["generation_config"]["speech_config"],
            [{"speaker": "left", "voice": "Puck"}, {"speaker": "right", "voice": "Kore"}],
        )
        self.assertEqual(
            body["input"][0]["content"][0]["annotations"],
            [{"type": "speech_metadata", "speaker": "left", "style": "warm"}],
        )

    async def test_stream(self):
        chunks = [
            b': keepalive\n\ndata: {"event_type":"step.start"}\n\ndata: {"delta":{"ty',
            b'pe":"audio","data":"AAAAAA==","sample_rate":16000}}\n\n',
            b'data: {"delta":{"type":"audio","data":"AAA="}}\n\n',
        ]
        self.replies.append((200, chunks))
        provider = self.client()
        frames = [f async for f in provider.synthesize_stream("Hello")]
        self.assertEqual(
            [(f.sample_rate, len(f.data), f.is_final) for f in frames],
            [(16000, 4, False), (16000, 2, False), (16000, 0, True)],
        )
        self.assertTrue(json.loads(self.requests[0][2])["stream"])
        self.assertEqual([f.is_final async for f in provider.synthesize_stream(" ")], [True])
        self.assertEqual(len(self.requests), 1)

    async def test_errors(self):
        provider = self.client()
        for response in (
            (200, b"{}"),
            reply(b"1"),
            reply(b"12", mime_type="audio/wav"),
            reply(bytes(4), channels=0),
            reply(bytes(4), sample_rate=-1),
            (200, b'{"output_audio":{"data":"??"}}'),
            (503, self.key.encode()),
        ):
            self.replies.append(response)
            with self.assertRaises(ProviderError) as error:
                await provider.synthesize("test")
            self.assertNotIn(self.key, str(error.exception))
        self.assertEqual(error.exception.status_code, 503)
        self.assertTrue(error.exception.retryable)

    async def test_catalogue(self):
        self.replies.extend(
            [
                (200, b'{"voices":[{"id":"one","language_code":"en-US"}],"next_page_token":"a+b"}'),
                (
                    200,
                    b'{"voices":[{"id":"two","type":"prebuilt","pitch":"high","language_code":"en-GB"}]}',
                ),
            ]
        )
        voices = await self.client().list_voices(language="en-GB")
        self.assertEqual([v.id for v in voices], ["two"])
        self.assertEqual(voices[0].attributes["pitch"], "high")
        self.assertIn("page_token=a%2Bb", self.requests[1][0])

    async def test_management(self):
        library = self.library()
        self.assertTrue(library.supports_design and library.supports_replication)
        for opts in (dict(description=" "), dict(description="warm", store=False)):
            with self.assertRaises(ValueError):
                await library.design_voice(**opts)
        self.assertFalse(self.requests)
        data = {
            "id": "voice_id",
            "display_name": "Reader",
            "expire_time": "2026-10-10T00:00:00Z",
            "sample_audio": {"data": encoded(wav())},
        }
        self.replies.extend([(200, json.dumps(data).encode())] * 2 + [(404, b"")] * 2)
        voice = await library.design_voice("warm", name="Reader")
        self.assertTrue(voice.stored)
        self.assertEqual(voice.sample.url, "data:audio/wav;base64," + encoded(wav()))
        self.assertEqual(json.loads(self.requests[0][2])["voice"]["prompted"]["input"], "warm")
        self.assertEqual(voice, await library.get_voice("voice_id"))
        self.assertIsNone(await library.get_voice("unknown"))
        await library.delete_voice("one/two")
        self.assertEqual(self.requests[-1][0], "/v1beta/voices/one%2Ftwo")

    async def test_recording_boundary(self):
        library = self.library()
        self.assertTrue(CONSENT_STATEMENTS["en-US"])
        for bad in (
            wav(16000),
            wav(channels=2),
            b"bad",
            AudioContent(url="https://example.com/file"),
        ):
            with self.assertRaises(ValueError):
                await library.replicate_voice(wav(), bad)
        self.assertFalse(self.requests)
        self.replies.extend(
            [
                (200, b'{"key":"temporary"}'),
                (500, b'{"error":{"message":"Consent flow failed"}}'),
                (500, b'{"error":"outage"}'),
            ]
        )
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "input.wav"
            path.write_bytes(wav())
            proof = AudioContent(url="data:audio/wav;base64," + encoded(wav()))
            voice = await library.replicate_voice(path, proof, store=False)
        self.assertFalse(voice.stored)
        self.assertEqual(voice.voice.id, "temporary")
        payload = json.loads(self.requests[0][2])
        self.assertFalse(payload["store"])
        for kind in ("source_audio", "consent_audio"):
            self.assertEqual(payload["voice"]["replicated"][kind]["data"], encoded(wav()))
        # The SDK may provide the public exception without the old implementation module.
        with (
            patch.dict(sys.modules, {"roomkit.voice.tts.library": None}),
            self.assertRaises(VoiceConsentError),
        ):
            await library.replicate_voice(wav(), wav())
        with self.assertRaises(ProviderError) as err:
            await library.replicate_voice(wav(), wav())
        self.assertEqual(err.exception.status_code, 500)
        self.assertTrue(err.exception.retryable)
