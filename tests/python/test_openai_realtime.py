"""Exercise the installed speech clients with local WebSocket peers."""

import asyncio
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.providers.ai import AIImagePart, AITextPart
from roomkit.voice import VoiceSession
from roomkit_providers.realtime.openai import OpenAIRealtimeConfig, OpenAIRealtimeProvider
from roomkit_providers.realtime.openai_live import (
    HostedReasoning,
    IntegratorReasoning,
    LiveDelegationPolicy,
    OpenAILiveConfig,
    OpenAILiveProvider,
)

KEY = "local-test-key"


@asynccontextmanager
async def peer():
    clients = asyncio.Queue()

    async def serve(ws):
        await clients.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(8), websockets.serve(serve, "127.0.0.1", 0) as server:
        port = server.sockets[0].getsockname()[1]
        yield f"ws://127.0.0.1:{port}/voice", clients


async def read(ws):
    return json.loads(await ws.recv())


class OpenAIVoiceTests(IsolatedAsyncioTestCase):
    def test_credentials_and_capabilities(self):
        for settings, provider, model in (
            (OpenAIRealtimeConfig, OpenAIRealtimeProvider, "gpt-realtime-2.1"),
            (OpenAILiveConfig, OpenAILiveProvider, "gpt-live-1.1"),
        ):
            config = settings(api_key=KEY)
            self.assertNotIn(KEY, repr(config))
            self.assertNotIn(KEY, config.model_dump_json())
            self.assertEqual(provider(config).model_name, model)
            with self.assertRaises(ValueError):
                provider(settings(api_key=""))
        live = OpenAILiveProvider(OpenAILiveConfig(api_key=KEY, delegation=IntegratorReasoning()))
        self.assertTrue(live.full_duplex)
        self.assertTrue(live.supports_integrator_delegation)
        hosted = OpenAILiveProvider(
            OpenAILiveConfig(
                api_key=KEY,
                delegation=HostedReasoning(model="backend", reasoning_effort="low"),
                delegation_policy=LiveDelegationPolicy(guidance="Use the weather tool."),
            )
        )
        self.assertFalse(hosted.supports_integrator_delegation)
        self.assertTrue(hosted.supports_tool_result_images)
        self.assertFalse(live.supports_tool_result_images)
        self.assertEqual(len(live.available_voices()), 33)
        self.assertEqual(len(OpenAIRealtimeProvider.available_voices()), 10)

    async def test_tools_settle_once_after_the_response(self):
        async with peer() as (endpoint, clients):
            api = OpenAIRealtimeProvider(OpenAIRealtimeConfig(api_key=KEY, base_url=endpoint))
            self.assertTrue(api.supports_tools)
            session = VoiceSession("s", "room", "caller", "voice")
            calls = asyncio.Queue()
            audio = asyncio.Queue()
            api.on_tool_call(lambda _, *args: calls.put_nowait(args))
            api.on_audio(lambda _, data: audio.put_nowait(data))
            async with asyncio.TaskGroup() as tasks:
                start = tasks.create_task(
                    api.connect(
                        session,
                        input_sample_rate=24000,
                        tools=[{"name": "weather", "tags": ["internal"]}],
                    )
                )
                ws = await clients.get()
                try:
                    hello = await read(ws)
                    self.assertEqual(
                        hello["session"]["tools"],
                        [
                            {
                                "name": "weather",
                                "type": "function",
                                "parameters": {"type": "object", "properties": {}},
                            }
                        ],
                    )
                    await ws.send(
                        json.dumps({"type": "session.updated", "session": {"id": "remote"}})
                    )
                    await start
                    await ws.send('{"type":"response.created"}')
                    for cid in ("one", "two"):
                        item = {
                            "type": "function_call",
                            "call_id": cid,
                            "name": "weather",
                            "arguments": '{"city":"Paris"}',
                        }
                        await ws.send(
                            json.dumps({"type": "response.output_item.done", "item": item})
                        )
                        self.assertEqual(await calls.get(), (cid, "weather", {"city": "Paris"}))
                    await api.submit_tool_result(session, "two", "cloudy")
                    self.assertEqual((await read(ws))["item"]["call_id"], "two")
                    self.assertTrue(api.supports_tool_result_images)
                    uri = "data:image/png;base64,AQA="
                    await api.submit_tool_parts(
                        session, "one", [AITextPart(text="cold"), AIImagePart(url=uri)]
                    )
                    self.assertEqual((await read(ws))["item"]["output"], "cold\n[image]")
                    self.assertEqual((await read(ws))["item"]["content"][1]["image_url"], uri)
                    await api.send_audio(session, b"\x01\x00")
                    self.assertEqual((await read(ws))["type"], "input_audio_buffer.append")
                    await ws.send('{"type":"response.done","response":{"status":"completed"}}')
                    self.assertEqual(await read(ws), {"type": "response.create"})
                    await ws.send('{"type":"response.created"}')
                    await ws.send('{"type":"response.output_audio.delta","delta":"AQA="}')
                    self.assertEqual(await audio.get(), b"\x01\x00")
                    await api.interrupt(session)
                    self.assertEqual(await read(ws), {"type": "response.cancel"})
                finally:
                    await api.close()

    async def test_late_tools_do_not_revive_cancelled_turns(self):
        async with peer() as (endpoint, clients), asyncio.TaskGroup() as tasks:
            api = OpenAIRealtimeProvider(OpenAIRealtimeConfig(api_key=KEY, base_url=endpoint))
            session = VoiceSession("s", "room", "caller", "voice")
            cancelled = asyncio.Queue()
            calls = asyncio.Queue()
            api.on_tool_call_cancelled(lambda _, ids: cancelled.put_nowait(ids))
            api.on_tool_call(lambda _session, cid, *_: calls.put_nowait(cid))
            start = tasks.create_task(
                api.connect(session, input_sample_rate=24000, tools=[{"name": "lookup"}])
            )
            ws = await clients.get()
            await read(ws)
            await ws.send('{"type":"session.updated","session":{"id":"remote"}}')
            await start
            try:
                for status in ("cancelled", "completed"):
                    await ws.send('{"type":"response.created"}')
                    item = {
                        "type": "function_call",
                        "call_id": status,
                        "name": "lookup",
                        "arguments": "{}",
                    }
                    await ws.send(json.dumps({"type": "response.output_item.done", "item": item}))
                    self.assertEqual(await calls.get(), status)
                    await ws.send(
                        json.dumps({"type": "response.done", "response": {"status": status}})
                    )
                    if status == "cancelled":
                        self.assertEqual(await cancelled.get(), [status])
                    await api.submit_tool_result(session, status, "value")
                self.assertEqual((await read(ws))["item"]["call_id"], "completed")
                self.assertEqual(await read(ws), {"type": "response.create"})
            finally:
                await api.close()

    async def test_call_audio_and_session_changes(self):
        async with peer() as (endpoint, clients), asyncio.TaskGroup() as tasks:
            api = OpenAIRealtimeProvider(OpenAIRealtimeConfig(api_key=KEY, base_url=endpoint))
            session = VoiceSession("s", "room", "caller", "voice")
            options = {
                "codec": "pcma",
                "language": "fr",
                "eagerness": "low",
                "reasoning_effort": "high",
            }
            start = tasks.create_task(
                api.connect(session, input_sample_rate=8000, provider_config=options)
            )
            ws = await clients.get()
            initial = (await read(ws))["session"]
            audio = initial["audio"]["input"]
            self.assertEqual(audio["format"], {"type": "audio/pcma"})
            self.assertEqual(audio["transcription"]["language"], "fr")
            self.assertEqual(audio["turn_detection"], {"type": "semantic_vad", "eagerness": "low"})
            self.assertEqual(initial["reasoning"], {"effort": "high"})
            await ws.send('{"type":"session.updated","session":{"id":"remote"}}')
            await start
            try:
                await api.send_audio(session, b"X")
                self.assertEqual((await read(ws))["audio"], "WA==")
                await api.reconfigure(
                    session,
                    tools=[],
                    provider_config={"image_detail": "high", "reasoning_effort": "low"},
                )
                self.assertEqual(
                    (await read(ws))["session"],
                    {"type": "realtime", "tools": [], "reasoning": {"effort": "low"}},
                )
                await api.inject_image(session, b"png", silent=True)
                self.assertEqual((await read(ws))["item"]["content"][0]["detail"], "high")
            finally:
                await api.close()

    async def test_application_delegation(self):
        async with peer() as (endpoint, clients), asyncio.TaskGroup() as tasks:
            api = OpenAILiveProvider(OpenAILiveConfig(api_key=KEY, base_url=endpoint))
            session = VoiceSession("s", "room", "caller", "voice")
            delegations = asyncio.Queue()
            api.on_delegation(lambda _, *args: delegations.put_nowait(args))
            start = tasks.create_task(api.connect(session))
            ws = await clients.get()
            self.assertEqual((await read(ws))["session"]["delegation"]["type"], "client")
            await ws.send('{"type":"session.started","session":{"id":"remote"}}')
            await start
            await ws.send(
                '{"type":"session.delegation.created","delegation":{"id":"lookup-1","target":"client"}}'
            )
            self.assertEqual(await delegations.get(), ("lookup-1", "integrator"))
            await api.submit_delegation_output(session, "lookup-1", "seven", spoken=True)
            self.assertEqual(
                await read(ws),
                {
                    "type": "session.commentary.append",
                    "delegation_id": "lookup-1",
                    "content": "seven",
                },
            )
            tasks.create_task(api.close())
            self.assertEqual(await read(ws), {"type": "session.close"})
            await ws.send('{"type":"session.closed"}')

    async def test_direct_offer(self):
        try:
            from roomkit.voice.realtime import WebRTCOffer
        except ImportError:
            api = OpenAILiveProvider(OpenAILiveConfig(api_key=KEY))
            with self.assertRaisesRegex(ImportError, "roomkit>=0.126"):
                await api.negotiate_webrtc(None)
            return
        sdp = (
            "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\n"
            "m=video 9 UDP/TLS/RTP/SAVPF 96 98\r\na=sendonly\r\na=rtpmap:98 H264/90000\r\n"
            "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n"
        )
        answer = sdp.replace("sendonly", "recvonly")
        requests = asyncio.Queue()

        async def serve(reader, writer):
            try:
                headers = (await reader.readuntil(b"\r\n\r\n")).decode().lower().splitlines()
                size = next(
                    int(h.split(":")[1]) for h in headers if h.startswith("content-length:")
                )
                await requests.put(json.loads(await reader.readexactly(size)))
                body = json.dumps(
                    {"session": {"id": "remote"}, "transport": {"type": "webrtc", "sdp": answer}}
                ).encode()
                writer.write(
                    b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\n"
                    + f"Content-Length: {len(body)}\r\n\r\n".encode()
                    + body
                )
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()

        async with asyncio.timeout(8), await asyncio.start_server(serve, "127.0.0.1", 0) as server:
            port = server.sockets[0].getsockname()[1]
            api = OpenAILiveProvider(
                OpenAILiveConfig(
                    api_key=KEY,
                    base_url=f"ws://127.0.0.1:{port}/v1/live/sessions",
                    model="gpt-live-1.2",
                    delegation=HostedReasoning(model="backend"),
                )
            )
            offer = WebRTCOffer(sdp=sdp, video=True)
            result = await api.negotiate_webrtc(offer)
            self.assertEqual(result, offer.accept("remote", answer))
            body = await requests.get()
            self.assertEqual(body["transport"], {"type": "webrtc", "sdp": sdp})
            self.assertEqual(body["session"]["delegation"]["responses"]["model"], "backend")
            await api.close()
