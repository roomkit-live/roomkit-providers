"""Check the Fish Audio request contract without contacting the service."""

import json
import unittest
from urllib.parse import parse_qs, urlsplit

import test_remote_tts
from roomkit.providers.ai import ProviderError
from roomkit.voice.voices import DialogueTurn
from roomkit_providers.tts.fish_audio import FishAudioTTSConfig, FishAudioTTSProvider


class Fish(unittest.IsolatedAsyncioTestCase):
    setUp = test_remote_tts.Service.setUp

    def client(self, **options):
        config = FishAudioTTSConfig(api_key=self.key, base_url=self.url, **options)
        self.assertNotIn(self.key, repr(config))
        self.assertNotIn(self.key, config.model_dump_json())
        return FishAudioTTSProvider(config)

    def test_reject_unknown_parameters(self):
        for opts in (dict(model="typo"), dict(sample_rate=32001), dict(speed=4), dict(latency="x")):
            with self.assertRaises(ValueError):
                self.client(**opts)

    async def test_stream(self):
        provider = self.client(voice="default", sample_rate=16000, speed=1.1)
        self.replies.append((200, [b"1", b"234", b"5"]))
        chunks = [c async for c in provider.synthesize_stream("Hello.", voice="explicit")]
        self.assertTrue(all(c.sample_rate == 16000 and len(c.data) % 2 == 0 for c in chunks))
        self.assertEqual(b"".join(c.data for c in chunks), b"1234")
        path, headers, body = self.requests[0]
        self.assertEqual(path, "/v1/tts")
        self.assertEqual(headers["model"], "drama-3")
        self.assertTrue(headers["Authorization"] == f"Bearer {self.key}")
        self.assertEqual(
            json.loads(body),
            dict(
                text="Hello.",
                format="pcm",
                reference_id="explicit",
                sample_rate=16000,
                latency="balanced",
                prosody={"speed": 1.1},
            ),
        )

    async def test_direction_only_skips_render(self):
        async for chunk in self.client(expressive=True).synthesize_stream("[annoyed]"):
            self.assertFalse(chunk.data)
        self.assertFalse(self.requests)

    async def test_dialogue(self):
        self.replies.append((200, b"12"))
        turns = [
            DialogueTurn(speaker="B", text="Hello <|speaker:1|>there.", style="annoyed"),
            DialogueTurn(speaker="A", text="Hi."),
        ]
        result = await self.client(expressive=True).synthesize_dialogue(turns, {"A": "a", "B": "b"})
        body = json.loads(self.requests[0][2])
        self.assertEqual(body["reference_id"], ["b", "a"])
        self.assertTrue(body["text"].startswith("<|speaker:0|>[annoyed] Hello"))
        self.assertEqual(body["text"].count("<|speaker:"), 2)
        self.assertTrue(result.url.startswith("data:audio/wav;base64,"))

    async def test_listing(self):
        own = {"_id": "a", "title": "Alice", "languages": ["en-US"], "tags": ["Female"]}
        for items in (
            [own],
            [
                own,
                {**own, "_id": "b"},
                {**own, "_id": "c", "tags": ["male"]},
                {**own, "_id": "d", "languages": ["en"]},
            ],
        ):
            self.replies.append((200, json.dumps({"items": items}).encode()))
        voices = await self.client().list_voices(language="en-US", gender="female", query="Alice")
        self.assertEqual([v.id for v in voices], ["a", "b"])
        self.assertIn("self=true", self.requests[0][0])
        args = parse_qs(urlsplit(self.requests[1][0]).query)
        self.assertEqual(args["title"], ["Alice"])
        self.assertEqual(args["language"], ["en"])

    async def test_errors(self):
        provider = self.client()
        for code in (403, 429, 503):
            for call in (provider.list_voices, lambda: provider.synthesize("Hello.")):
                self.replies.append((code, self.key.encode()))
                with self.assertRaises(ProviderError) as raised:
                    await call()
                self.assertEqual(raised.exception.status_code, code)
                self.assertEqual(raised.exception.retryable, code != 403)
                self.assertNotIn(self.key, str(raised.exception))
