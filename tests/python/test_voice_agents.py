"""Exercise both hosted agents through the public API with local peers."""

import asyncio
import base64
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.providers.ai import ProviderError
from roomkit.voice import VoiceSession
from roomkit_providers.realtime.deepgram import DeepgramAgentConfig, DeepgramAgentProvider
from roomkit_providers.realtime.elevenlabs import (
    ElevenLabsRealtimeConfig,
    ElevenLabsRealtimeProvider,
)

TOKEN = "local-placeholder"


@asynccontextmanager
async def peer():
    clients = asyncio.Queue()

    async def handle(ws):
        await clients.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(6), websockets.serve(handle, "127.0.0.1", 0) as server:
        yield f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}", clients


async def receive(ws):
    return json.loads(await ws.recv())


class AgentTests(IsolatedAsyncioTestCase):
    def setUp(self):
        self.session = VoiceSession("s", "room", "caller", "voice")

    async def test_deepgram_settings_tools_and_barge_in(self):
        async with peer() as (url, clients):
            config = DeepgramAgentConfig(api_key=TOKEN, base_url=url, greeting="Hello")
            agent = DeepgramAgentProvider(config)
            self.assertNotIn(TOKEN, repr(config))
            self.assertTrue(agent.available_voices())
            heard = asyncio.Queue()
            agent.on_transcription(lambda _, *args: heard.put_nowait(args))
            tools = asyncio.Queue()
            agent.on_tool_call(lambda _, *args: tools.put_nowait(args))
            audio = asyncio.Queue()
            agent.on_audio(lambda _, data: audio.put_nowait(data))
            started = asyncio.Event()
            agent.on_speech_start(lambda _: started.set())
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(
                    agent.connect(
                        self.session,
                        tools=[{"name": "lookup", "tags": ["x"]}],
                        system_prompt="Base",
                        provider_config={
                            "think_model": "other",
                            "settings": {"agent": {"listen": {"provider": {"keyterms": ["city"]}}}},
                        },
                    )
                )
                ws = await clients.get()
                self.assertEqual(ws.request.headers["authorization"], f"Token {TOKEN}")
                await ws.send('{"type":"Welcome","request_id":"req"}')
                setup = await receive(ws)
                self.assertEqual(setup["agent"]["greeting"], "Hello")
                self.assertEqual(setup["agent"]["listen"]["provider"]["keyterms"], ["city"])
                fn = setup["agent"]["think"]["functions"][0]
                self.assertNotIn("tags", fn)
                self.assertEqual(fn["parameters"], {"type": "object", "properties": {}})
                await ws.send('{"type":"SettingsApplied"}')
            await agent.send_audio(self.session, b"ab")
            self.assertEqual(await ws.recv(), b"ab")
            await ws.send(b"cd")
            self.assertEqual(await audio.get(), b"cd")
            await ws.send('{"type":"ConversationText","role":"assistant","content":"One"}')
            await ws.send('{"type":"ConversationText","role":"assistant","content":"two"}')
            await ws.send('{"type":"UserStartedSpeaking"}')
            await started.wait()
            self.assertEqual(
                [heard.get_nowait() for _ in range(3)],
                [
                    ("One", "assistant", False),
                    (" two", "assistant", False),
                    ("One two", "assistant", True),
                ],
            )
            await ws.send(
                '{"type":"FunctionCallRequest","functions":[{"id":"server","client_side":false},{"id":"1","name":"lookup","arguments":"{}","thought_signature":"sig"}]}'
            )
            self.assertEqual(await tools.get(), ("1", "lookup", {}))
            await agent.submit_tool_result(self.session, "1", "reply")
            self.assertEqual(
                await receive(ws),
                {
                    "type": "FunctionCallResponse",
                    "id": "1",
                    "name": "lookup",
                    "content": "reply",
                    "thought_signature": "sig",
                },
            )
            await agent.inject_text(self.session, "data", role="user", silent=True)
            prompt = (await receive(ws))["prompt"]
            self.assertIn("<context>", prompt)
            await agent.reconfigure(self.session, temperature=0.2)
            update = await receive(ws)
            self.assertEqual(update["think"]["prompt"], prompt)
            self.assertEqual(update["think"]["provider"]["model"], "other")
            await agent.disconnect(self.session)

    async def test_elevenlabs_calls_audio_and_corrections(self):
        async with peer() as (url, clients):
            config = ElevenLabsRealtimeConfig(
                api_key=TOKEN, agent_id="test", base_url=url, response_idle_ms=50
            )
            agent = ElevenLabsRealtimeProvider(config)
            self.assertTrue(agent.available_voices())
            self.assertFalse(agent.supports_mid_session_reconfigure)
            tools = asyncio.Queue()
            agent.on_tool_call(lambda _, *args: tools.put_nowait(args))
            audio = asyncio.Queue()
            agent.on_audio(lambda _, data: audio.put_nowait(data))
            captions = asyncio.Queue()
            agent.on_transcription(lambda _, *args: captions.put_nowait(args))
            ended = asyncio.Event()
            agent.on_response_end(lambda _: ended.set())
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(
                    agent.connect(
                        self.session,
                        output_sample_rate=16000,
                        voice="v",
                        provider_config={"language": "en", "speed": 1.7},
                    )
                )
                ws = await clients.get()
                self.assertIn("agent_id=test", ws.request.path)
                self.assertEqual(ws.request.headers["xi-api-key"], TOKEN)
                setup = await receive(ws)
                self.assertEqual(
                    setup["conversation_config_override"]["tts"], {"voice_id": "v", "speed": 1.2}
                )
                await ws.send(
                    '{"type":"conversation_initiation_metadata","conversation_initiation_metadata_event":{"conversation_id":"id"}}'
                )
            self.assertEqual(self.session.provider_session_id, "id")
            await ws.send('{"type":"ping","ping_event":{"event_id":8}}')
            self.assertEqual(await receive(ws), {"type": "pong", "event_id": 8})
            await agent.send_audio(self.session, b"ab")
            self.assertEqual(base64.b64decode((await receive(ws))["user_audio_chunk"]), b"ab")
            await ws.send(
                '{"type":"client_tool_call","client_tool_call":{"tool_name":"lookup","tool_call_id":"real","parameters":{"tool_call_id":"other"}}}'
            )
            self.assertEqual(await tools.get(), ("real", "lookup", {"tool_call_id": "other"}))
            await ws.send('{"type":"audio","audio_event":{"event_id":5,"audio_base_64":"YWI="}}')
            self.assertEqual(await audio.get(), b"ab")
            await asyncio.sleep(0.09)
            self.assertFalse(ended.is_set())
            await agent.submit_tool_error(self.session, "real", "unavailable")
            self.assertEqual(
                await receive(ws),
                {
                    "type": "client_tool_result",
                    "tool_call_id": "real",
                    "result": "unavailable",
                    "is_error": True,
                },
            )
            await ended.wait()
            await ws.send(
                '{"type":"agent_response_correction","agent_response_correction_event":{"corrected_agent_response":"Short"}}'
            )
            self.assertEqual(await captions.get(), ("Short", "assistant", True))
            await agent.inject_text(self.session, "later", silent=True)
            self.assertEqual(await receive(ws), {"type": "contextual_update", "text": "later"})
            await agent.interrupt(self.session)
            self.assertEqual(await receive(ws), {"type": "user_activity"})
            await agent.disconnect(self.session)

    async def test_signed_url_replays_greeting_and_expires_pending_tool(self):
        async with peer() as (url, clients):
            requests = asyncio.Queue()

            async def api(reader, writer):
                data = await reader.readuntil(b"\r\n\r\n")
                requests.put_nowait(data.decode("ascii").lower())
                body = json.dumps(
                    {"voices": [{"voice_id": "custom", "name": "Example - sample"}]}
                    if b"/v1/voices" in data
                    else {"signed_url": url + "/private?token=local"}
                ).encode()
                writer.write(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                    b"Connection: close\r\n\r\n" + body
                )
                await writer.drain()
                writer.close()
                await writer.wait_closed()

            async with await asyncio.start_server(api, "127.0.0.1", 0) as server:
                config = ElevenLabsRealtimeConfig(
                    api_key=TOKEN,
                    agent_id="private id",
                    base_url=f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}",
                    requires_auth=True,
                    tool_timeout_s=0.05,
                )
                agent = ElevenLabsRealtimeProvider(config)
                self.assertEqual(
                    [(v.id, v.name) for v in await agent.list_voices()], [("custom", "Example")]
                )
                self.assertIn("get /v1/voices ", await requests.get())
                audio = asyncio.Queue()
                cancelled = asyncio.Queue()
                agent.on_audio(lambda _, data: audio.put_nowait(data))
                agent.on_tool_call_cancelled(lambda _, ids: cancelled.put_nowait(ids))
                agent.on_tool_call(lambda *_: None)
                async with asyncio.TaskGroup() as tasks:
                    tasks.create_task(agent.connect(self.session))
                    request = await requests.get()
                    self.assertIn(
                        "get /v1/convai/conversation/get-signed-url?agent_id=private+id ", request
                    )
                    self.assertIn(f"xi-api-key: {TOKEN}", request)
                    ws = await clients.get()
                    self.assertEqual(ws.request.path, "/private?token=local")
                    self.assertNotIn("xi-api-key", ws.request.headers)
                    await receive(ws)
                    await ws.send(
                        '{"type":"audio","audio_event":{"event_id":1,"audio_base_64":"YWQ="}}'
                    )
                    await ws.send(
                        '{"type":"conversation_initiation_metadata","conversation_initiation_metadata_event":{"conversation_id":"private"}}'
                    )
                self.assertEqual(await audio.get(), b"ad")
                await ws.send(
                    '{"type":"client_tool_call","client_tool_call":{"tool_name":"lookup","tool_call_id":"slow","parameters":{}}}'
                )
                error = await receive(ws)
                self.assertTrue(error["is_error"])
                self.assertEqual(error["tool_call_id"], "slow")
                self.assertEqual(await cancelled.get(), ["slow"])
                await agent.submit_tool_result(self.session, "slow", "late")
                await agent.send_audio(self.session, b"ab")
                self.assertIn("user_audio_chunk", await receive(ws))
                await agent.disconnect(self.session)

    def test_rejects_insecure_remote_connections_without_exposing_keys(self):
        for cls, config in [
            (
                DeepgramAgentProvider,
                DeepgramAgentConfig(api_key=TOKEN, base_url="ws://example.net"),
            ),
            (
                ElevenLabsRealtimeProvider,
                ElevenLabsRealtimeConfig(
                    api_key=TOKEN, agent_id="remote", base_url="ws://example.net"
                ),
            ),
        ]:
            with self.assertRaises(ValueError) as caught:
                cls(config)
            self.assertNotIn(TOKEN, str(caught.exception))

    async def test_refused_settings_do_not_echo_the_customer_endpoint(self):
        async with peer() as (url, clients):
            config = DeepgramAgentConfig(
                api_key=TOKEN,
                base_url=url,
                speak_provider={"type": "eleven_labs"},
                speak_endpoint={
                    "url": "wss://example.org",
                    "headers": {"xi-api-key": "custom-token"},
                },
            )
            self.assertNotIn("custom-token", repr(config))
            agent = DeepgramAgentProvider(config)

            async def reject():
                ws = await clients.get()
                await ws.send('{"type":"Welcome"}')
                setup = await receive(ws)
                self.assertEqual(setup["agent"]["speak"]["provider"], {"type": "eleven_labs"})
                await ws.send(json.dumps({"type": "Error", "description": setup}))

            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(reject())
                with self.assertRaises(ProviderError) as caught:
                    await agent.connect(self.session)
                self.assertNotIn("custom-token", str(caught.exception))
                self.assertFalse(agent.is_responding(self.session.id))

    async def test_rejects_an_agent_returning_the_wrong_pcm_rate(self):
        async with peer() as (url, clients):
            agent = ElevenLabsRealtimeProvider(
                ElevenLabsRealtimeConfig(api_key=TOKEN, agent_id="test", base_url=url)
            )

            async def mismatch():
                ws = await clients.get()
                await receive(ws)
                await ws.send(
                    '{"type":"conversation_initiation_metadata",'
                    '"conversation_initiation_metadata_event":{"conversation_id":"test",'
                    '"agent_output_audio_format":"pcm_24000"}}'
                )

            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(mismatch())
                with self.assertRaisesRegex(ProviderError, "pcm_16000"):
                    await agent.connect(self.session)
