"""Voice integrations run against loopback peers with no account or accelerator."""

import asyncio
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase
from unittest.mock import AsyncMock, patch

import websockets
from fake_endpoint import EVENT_STREAM, Fake, Reads
from fake_openai import call_events
from roomkit.providers.ai import AIContext, AIMessage, AITool, ProviderError, StreamToolCall
from roomkit.voice import VoiceSession
from roomkit_providers import _native
from roomkit_providers.elevenlabs import ElevenLabs
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig
from roomkit_providers.realtime.fish_atd import FishAtd
from roomkit_providers.realtime.fish_audio import FishAudioRealtimeConfig, FishAudioRealtimeProvider
from roomkit_providers.realtime.soniox import SonioxOmnioConfig, SonioxOmnioProvider
from roomkit_providers.stt.deepgram import DeepgramSTTConfig, DeepgramSTTProvider
from roomkit_providers.stt.inworld import InworldSTTConfig, InworldSTTProvider

KEY = "private-fixture"


@asynccontextmanager
async def peer():
    connections = asyncio.Queue()

    async def listen(ws):
        await connections.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(6), websockets.serve(listen, "127.0.0.1", 0) as server:
        yield server.sockets[0].getsockname()[1], connections


class VoiceUpdates(IsolatedAsyncioTestCase):
    async def test_gemma_gateway_streamed_function(self):
        fake = await Fake().start()
        self.addAsyncCleanup(fake.stop)
        config = OpenAIConfig.assemblyai_gemma(KEY)
        self.assertEqual(config.base_url, "https://llm-gateway.assemblyai.com/v1")
        self.assertEqual(config.model, "assemblyai-gemma-4-31b")
        config = config.model_copy(update={"base_url": f"http://127.0.0.1:{fake.port}/v1"})
        provider = OpenAI(config)
        self.addAsyncCleanup(provider.close)
        events = call_events("lookup_order", '{"number":"1042"}', model=config.model)
        fake.answer(Reads(200, EVENT_STREAM, events))
        ctx = AIContext(
            messages=[AIMessage(role="user", content="Order 1042")],
            tools=[
                AITool(
                    name="lookup_order",
                    description="Find order",
                    parameters={"type": "object", "properties": {"number": {"type": "string"}}},
                )
            ],
        )
        parts = [part async for part in provider.generate_structured_stream(ctx)]
        (request,) = fake.seen
        body = json.loads(request.body)
        self.assertEqual(request.target, "/v1/chat/completions")
        self.assertTrue(body["stream"])
        self.assertEqual(body["model"], config.model)
        self.assertEqual(body["tools"][0]["function"]["name"], "lookup_order")
        (call,) = [part for part in parts if isinstance(part, StreamToolCall)]
        self.assertEqual((call.name, call.arguments), ("lookup_order", {"number": "1042"}))

    async def test_deepgram_uses_flux_for_pinned_models(self):
        for model, override in [("flux-general-en-v1.5", False), ("flux-general-multi-v1.5", True)]:
            config = DeepgramSTTConfig(api_key=KEY, model=model, eot_timeout_ms=1500)
            self.assertNotIn(KEY, config.model_dump_json())
            provider = DeepgramSTTProvider(config)
            self.addAsyncCleanup(provider.close)
            self.assertTrue(provider.keeps_stream_across_turns)
            self.assertEqual(provider.supports_language_override, override)
        nova = DeepgramSTTProvider(DeepgramSTTConfig(api_key=KEY, model="nova-3"))
        self.addAsyncCleanup(nova.close)
        self.assertTrue(nova.supports_streaming)

    async def test_inworld_capabilities_and_privacy(self):
        config = InworldSTTConfig(api_key=KEY, prompts=["RoomKit"])
        self.assertNotIn(KEY, repr(config))
        self.assertNotIn(KEY, config.model_dump_json())
        provider = InworldSTTProvider(config)
        self.addAsyncCleanup(provider.close)
        self.assertTrue(provider.supports_streaming)
        self.assertTrue(provider.supports_speech_end)
        self.assertTrue(provider.keeps_stream_across_turns)
        self.assertTrue(provider.supports_language_override)
        with self.assertRaises(ValueError):
            InworldSTTConfig(api_key=KEY, end_of_turn_confidence_threshold=2)

    async def test_omnio_state_and_user_event(self):
        async with peer() as (port, connections):
            provider = SonioxOmnioProvider(
                SonioxOmnioConfig(api_key=KEY, base_url=f"ws://127.0.0.1:{port}/interactions")
            )
            session = VoiceSession("s", "room", "caller", "voice")
            try:
                start = asyncio.create_task(provider.connect(session))
                ws = await connections.get()
                self.assertEqual(ws.request.headers["Authorization"], f"Bearer {KEY}")
                create = json.loads(await ws.recv())
                self.assertEqual(create["model"], "omnio-v1")
                self.assertTrue(create["user_events_enabled"])
                await ws.send(
                    json.dumps(
                        dict(
                            type="interaction_ready",
                            interaction_id="i",
                            input_num_channels=1,
                            input_format="pcm_s16le",
                            output_format="pcm_s16le",
                            input_sample_rate=16000,
                            output_sample_rate=24000,
                        )
                    )
                )
                await start
                await provider.set_state(session, "cart", "one item")
                self.assertEqual(
                    json.loads(await ws.recv()),
                    {"type": "state", "name": "cart", "content": "one item"},
                )
                await provider.user_event(session, "checkout")
                self.assertEqual(
                    json.loads(await ws.recv()),
                    {"type": "event", "source": "user", "content": "checkout"},
                )
                await provider.set_state(session, "cart", None)
                self.assertIsNone(json.loads(await ws.recv())["content"])
            finally:
                await provider.close()

    async def test_local_fish_has_no_credential_or_model_query(self):
        async with peer() as (port, connections):
            provider = FishAudioRealtimeProvider(FishAudioRealtimeConfig.local(port))
            session = VoiceSession("s", "room", "caller", "voice")
            try:
                start = asyncio.create_task(provider.connect(session, input_sample_rate=24000))
                ws = await connections.get()
                self.assertNotIn("Authorization", ws.request.headers)
                self.assertEqual(ws.request.path, "/v1/realtime")
                await ws.send('{"type":"session.created","session":{"id":"local"}}')
                config = json.loads(await ws.recv())["session"]
                self.assertIsNone(config["audio"]["input"]["transcription"])
                await ws.send('{"type":"session.updated","session":{"id":"local"}}')
                await start
            finally:
                await provider.close()

    async def test_atd_read_and_audio_can_overlap(self):
        async with peer() as (port, connections), FishAtd(port) as detector:
            ws = await connections.get()
            self.assertEqual(ws.request.path, "/v1/atd/session?sr=16000")
            read = asyncio.create_task(detector.next_tick())
            await detector.playing(True)
            await detector.audio(bytes(10720))
            self.assertEqual(json.loads(await ws.recv()), {"type": "playing", "value": True})
            self.assertEqual(await ws.recv(), bytes(10720))
            event = {"type": "turn_start", "how": "taken", "start_ms": 0}
            await ws.send(
                json.dumps(
                    dict(
                        type="tick",
                        k=0,
                        end_ms=320,
                        token="taken",
                        p_speak=0.99,
                        p_eot=0.0,
                        events=[event],
                    )
                )
            )
            self.assertEqual((await read)["events"], [event])

    async def test_voice_operations_keep_credentials_separate_and_reject_bad_ids(self):
        api = ElevenLabs(KEY)
        with patch.object(_native, "agent_media", AsyncMock(return_value='{"id":"job"}')) as send:
            self.assertEqual((await api.voice_checks("agent", synthetic_voice=False))["id"], "job")
            key, request = send.call_args.args
            self.assertEqual(key, KEY)
            self.assertNotIn(KEY, request)
            self.assertIs(json.loads(request)["synthetic_voice"], False)
            self.assertIsNone(json.loads(request)["human_voice"])
        with self.assertRaises(ProviderError):
            await api.lipsync_status("../invalid")
