"""Exercise Gradium dialogues and ElevenLabs continuity across the native binding."""

import asyncio
import json
import unittest
from unittest.mock import patch

import test_remote_tts
import websockets
from roomkit.providers.ai import ProviderError
from roomkit.voice import DialogueTurn, TTSContext, TTSContextLevel
from roomkit.voice.tts.context import ConversationTurn
from roomkit_providers import _native
from roomkit_providers.tts.elevenlabs import ElevenLabsConfig, ElevenLabsTTSProvider
from roomkit_providers.tts.gradium import GradiumTTSConfig, GradiumTTSProvider


def at(config, peer):
    dump = type(config).model_dump_json

    def local(self):
        return json.dumps({**json.loads(dump(self)), "_test_peer": peer})

    return patch.object(type(config), "model_dump_json", local)


class Contracts(unittest.TestCase):
    def test_timeline_is_an_explicit_capability(self):
        with self.assertRaisesRegex(ValueError, "does not support dialogue events"):
            _native._Synthesizer.dialogue_events("elevenlabs", "{}", {}, {}, False)

    def test_capabilities(self):
        tts = ElevenLabsTTSProvider(
            ElevenLabsConfig(api_key="fixture", stream_input=True, model_id="eleven_v3")
        )
        self.assertFalse(tts.supports_streaming_input)
        self.assertEqual(tts.context_level, TTSContextLevel.NONE)
        self.assertTrue(tts.available_voices())
        grad = GradiumTTSProvider(GradiumTTSConfig(api_key="fixture"))
        self.assertTrue(grad.supports_dialogue_streaming)
        self.assertEqual(grad.max_dialogue_speakers, 3)
        self.assertTrue(grad.supports_streaming_input)


@unittest.skipUnless(hasattr(_native, "_scripted"), "requires a testing build")
class Local(unittest.IsolatedAsyncioTestCase):
    setUp = test_remote_tts.Service.setUp

    def provider(self, config, cls):
        self.enterContext(at(config, self.url.removeprefix("http://")))
        tts = cls(config)
        self.addAsyncCleanup(tts.close)
        return tts

    async def test_elevenlabs_request_context_and_release(self):
        tts = self.provider(
            ElevenLabsConfig(api_key=self.key, output_format="pcm_16000"), ElevenLabsTTSProvider
        )
        self.assertEqual(tts.context_level, TTSContextLevel.SELF)
        self.replies.extend([(200, bytes(2))] * 3)

        async def say(turn, history):
            ctx = TTSContext(context_id="call", next_turn_id=turn, turns=history)
            frames = [c async for c in tts.synthesize_stream("Hello", context=ctx)]
            self.assertTrue(frames[-1].is_final)
            return json.loads(self.requests[-1][2])

        first = await say("a", ())
        self.assertNotIn("previous_request_ids", first)
        history = (
            ConversationTurn(turn_id="a", role="assistant", participant_id="agent", text="Hello"),
        )
        second = await say("b", history)
        self.assertEqual(second["previous_request_ids"], ["speech-1"])
        tts.release_context("call")
        self.assertNotIn("previous_request_ids", await say("c", history))

    async def test_status_and_no_key_or_body(self):
        tts = self.provider(ElevenLabsConfig(api_key=self.key), ElevenLabsTTSProvider)
        for code, retry in [(403, False), (429, True), (503, True)]:
            self.replies.append((code, self.key.encode()))
            with self.assertRaises(ProviderError) as failure:
                await tts.synthesize("Hello")
            self.assertNotIn(self.key, str(failure.exception))
            self.assertEqual(failure.exception.status_code, code)
            self.assertEqual(failure.exception.retryable, retry)

    async def test_gradium_catalog_and_filters(self):
        tts = self.provider(GradiumTTSConfig(api_key=self.key), GradiumTTSProvider)
        self.replies.append(
            (200, b'{"voices":[{"uid":"one","language":"fr"},{"uid":"two","name":"Second"}]}')
        )
        self.assertEqual([v.id for v in await tts.list_voices(language="fr")], ["one"])
        self.assertEqual(len(await tts.list_voices()), 2)
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(self.requests[0][0], "/api/voices/?limit=0&include_catalog=1")
        self.assertEqual(self.requests[0][1]["x-api-key"], self.key)

    async def test_gradium_audio_and_word_times(self):
        incoming = []

        async def peer(ws):
            incoming.append(json.loads(await ws.recv()))
            await ws.send('{"type":"ready","sample_rate":16000}')
            while True:
                line = json.loads(await ws.recv())
                if line["type"] == "end_of_stream":
                    break
                incoming.append(line)
            await ws.send('{"type":"text","stream_id":0,"text":"Hello","start_s":0.1,"stop_s":0.4}')
            await ws.send('{"type":"audio","audio":"AAA="}')
            await ws.send('{"type":"end_of_stream"}')

        server = await self.enterAsyncContext(websockets.serve(peer, "127.0.0.1", 0))
        cfg = GradiumTTSConfig(
            api_key=self.key,
            turn_gap=4,
            padding_bonus=-0.5,
            temperature=0.7,
            json_config={"temp": 0.4},
        )
        self.enterContext(at(cfg, f"127.0.0.1:{server.sockets[0].getsockname()[1]}"))
        provider = GradiumTTSProvider(cfg)
        self.addAsyncCleanup(provider.close)
        cast = {"Zoe": "z", "Ada": "a"}
        script = [
            DialogueTurn(speaker="Zoe", text="Hello"),
            DialogueTurn(speaker="Ada", text="Again"),
        ]

        async def turns():
            for turn in script:
                yield turn

        async with asyncio.timeout(5):
            events = [e async for e in provider.dialogue_events(turns(), cast)]
            self.assertEqual(events[0].speaker, "Ada")
            self.assertEqual(events[0].text, "Hello")
            self.assertEqual(events[0].start_s, 0.1)
            self.assertEqual(events[1].audio.data, bytes(2))
            self.assertEqual(incoming[0]["json_config"]["temp"], 0.4)
            self.assertEqual(incoming[0]["json_config"]["turn_gap"], 4)
            self.assertEqual(incoming[1]["speaker_id"], 1)
            incoming.clear()
            result = await provider.synthesize_dialogue(script, cast)
            self.assertEqual(result.mime_type, "audio/wav")
            self.assertEqual(incoming[0]["voice_id"], "z")
            frames = [f async for f in provider.synthesize_dialogue_stream_input(turns(), cast)]
            self.assertTrue(frames[-1].is_final)
