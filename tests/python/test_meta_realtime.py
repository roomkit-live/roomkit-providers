"""Exercise the installed speech bridge and RoomKit's client-side reasoning loop."""

import asyncio
import base64
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit import HookExecution, HookResult, HookTrigger, RealtimeVoiceChannel, RoomKit
from roomkit.voice import VoiceSession
from roomkit.voice.realtime.mock import MockRealtimeTransport
from roomkit.voice.realtime.reasoning import ReasoningBackend, ReasoningOutput
from roomkit_providers.realtime.meta import MetaRealtimeConfig, MetaRealtimeProvider

KEY = "offline-muse-key-123456"
LOOKUP = {
    "name": "lookup",
    "description": "Look up shop hours",
    "parameters": {
        "type": "object",
        "properties": {"city": {"type": "string"}},
        "required": ["city"],
    },
}


@asynccontextmanager
async def peer(mode, **kwargs):
    connections = asyncio.Queue()

    async def listen(ws):
        await connections.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(8), websockets.serve(listen, "127.0.0.1", 0) as server:
        config = MetaRealtimeConfig(
            api_key=KEY,
            delegation=mode,
            base_url=f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/voice/realtime",
            **kwargs,
        )
        provider = MetaRealtimeProvider(config)
        try:
            yield provider, connections
        finally:
            await provider.close()


async def emit(ws, kind, **body):
    await ws.send(json.dumps({"type": kind, "message": {"type": kind, **body}}))


async def next_message(ws):
    while True:
        event = json.loads(await ws.recv())
        if event["type"] != "input_audio_buffer.append":
            return event["message"]
        assert not any(base64.b64decode(event["message"]["audio"]))


class Backend(ReasoningBackend):
    def __init__(self):
        self.received = []

    async def run(self, request):
        self.received.append([line.text for line in request.transcript])
        yield ReasoningOutput("Checking the order", spoken=False)
        yield ReasoningOutput("It was delivered.", spoken=True, is_final=True)


class ToolBackend(ReasoningBackend):
    def __init__(self, calls):
        self.calls = calls
        self.results = []
        self.tools = []

    async def run(self, request):
        self.tools = [t["name"] for t in request.tools]
        self.results = await asyncio.gather(
            *(request.execute_tool(name, args) for name, args in self.calls)
        )
        yield ReasoningOutput("Done", spoken=True, is_final=True)


async def delegate(ws, mode, calls):
    await emit(ws, "conversation.item.input_audio_transcription.delta", delta="Check hours")
    await emit(ws, "conversation.delegation.created", delegation_id="d")
    if mode == "RESPONSES":
        for i, (name, args) in enumerate(calls):
            await emit(
                ws,
                "delegation.tool_call",
                delegation_id="d",
                call_id=f"c{i}",
                name=name,
                arguments=json.dumps(args),
            )
        await emit(ws, "delegation.response.done", delegation_id="d", status="completed")


@asynccontextmanager
async def tool_session(mode, calls, handler):
    async with peer(mode) as (provider, connections):
        kit = RoomKit()
        backend = ToolBackend(calls) if mode == "CLIENT" else None
        channel = RealtimeVoiceChannel(
            "voice",
            provider=provider,
            transport=MockRealtimeTransport(),
            input_sample_rate=24000,
            output_sample_rate=24000,
            tools=[LOOKUP],
            tool_handler=handler,
            reasoning_backend=backend,
        )
        kit.register_channel(channel)

        @kit.hook(HookTrigger.BEFORE_TOOL_USE, HookExecution.SYNC)
        async def deny(event, ctx):
            if event.arguments.get("city") == "blocked":
                return HookResult.block("Shop unavailable")
            return HookResult.allow()

        try:
            await kit.create_room(room_id="r")
            await kit.attach_channel("r", "voice")
            async with asyncio.TaskGroup() as tasks:
                start = tasks.create_task(channel.start_session("r", "caller", "peer"))
                ws = await connections.get()
                await ws.recv()
                await emit(ws, "session.created", session={"id": "remote"})
                session = await start
            await delegate(ws, mode, calls)
            yield channel, session, ws, backend, connections
        finally:
            await kit.close()


class MuseTests(IsolatedAsyncioTestCase):
    def test_offline_configuration_and_catalog(self):
        config = MetaRealtimeConfig(api_key=KEY)
        self.assertNotIn(KEY, repr(config))
        self.assertNotIn(KEY, config.model_dump_json())
        provider = MetaRealtimeProvider(config)
        self.assertFalse(provider.full_duplex)
        self.assertFalse(provider.supports_tools)
        self.assertFalse(provider.supports_integrator_delegation)
        self.assertFalse(provider.supports_mid_session_reconfigure)
        self.assertEqual(provider.available_models()[0].id, "muse-realtime-voice-1.0")
        self.assertIn("cedar", [v.id for v in provider.available_voices() if v.language == "fr-FR"])
        with self.assertRaises(ValueError):
            MetaRealtimeProvider(MetaRealtimeConfig(api_key=""))
        with self.assertRaises(ValueError):
            MetaRealtimeProvider(MetaRealtimeConfig(api_key=KEY, web_search=True))

    async def test_client_delegation_uses_partials_before_a_late_final(self):
        history = [{"role": "user", "text": "Order #123"}]
        async with peer(
            "CLIENT", delegation_instructions="Check orders", preseeded_history=history
        ) as (p, connections):
            self.assertTrue(p.supports_integrator_delegation)
            self.assertFalse(p.supports_tools)
            backend = Backend()
            kit = RoomKit()
            channel = RealtimeVoiceChannel(
                "voice",
                provider=p,
                transport=MockRealtimeTransport(),
                input_sample_rate=24000,
                output_sample_rate=24000,
                reasoning_backend=backend,
            )
            kit.register_channel(channel)
            try:
                await kit.create_room(room_id="r")
                await kit.attach_channel("r", "voice")
                async with asyncio.TaskGroup() as tasks:
                    start = tasks.create_task(channel.start_session("r", "caller", "peer"))
                    ws = await connections.get()
                    self.assertNotIn("authorization", ws.request.headers)
                    hello = json.loads(await ws.recv())
                    self.assertEqual(hello["authorization"], {"access_token": KEY})
                    self.assertEqual(hello["session"]["delegation"], {"type": "CLIENT"})
                    self.assertEqual(hello["session"]["preseeded_history"], history)
                    self.assertEqual(hello["session"]["delegation_instructions"], "Check orders")
                    self.assertFalse(start.done())
                    await emit(ws, "session.created", session={"id": "remote"})
                    session = await start
                    self.assertEqual(session.provider_session_id, "remote")
                    kind = "conversation.item.input_audio_transcription."
                    for part in ["Where is", " my order?"]:
                        await emit(ws, kind + "delta", delta=part)
                    await emit(ws, "conversation.delegation.created", delegation_id="opaque:1")
                    await emit(ws, kind + "completed", transcript="Where is my order?")
                    note = (await next_message(ws))["item"]
                    self.assertEqual(note["role"], "developer")
                    self.assertIn("Checking the order", note["content"][0]["text"])
                    answer = (await next_message(ws))["item"]
                    self.assertEqual(answer["role"], "delegation_output")
                    self.assertEqual(answer["delegation_id"], "opaque:1")
                    self.assertEqual(answer["content"][0]["text"], "It was delivered.")
                    self.assertEqual(await next_message(ws), {"type": "response.create"})
                    self.assertEqual(backend.received, [["Where is my order?"]])
            finally:
                await kit.close()

    async def test_client_tool_gate_and_out_of_order_completion(self):
        await self._check_tools("CLIENT")

    async def test_hosted_tool_gate_and_out_of_order_completion(self):
        await self._check_tools("RESPONSES")

    async def _check_tools(self, mode):
        calls = [
            ("undeclared", {}),
            ("lookup", {}),
            ("lookup", {"city": "blocked"}),
            ("lookup", {"city": "Montreal"}),
            ("lookup", {"city": "London"}),
        ]
        completed = []
        london = asyncio.Event()

        async def lookup(name, arguments):
            city = arguments.get("city")
            if city == "Montreal":
                await london.wait()
            completed.append((name, city))
            london.set()
            return {"city": city}

        async with tool_session(mode, calls, lookup) as (channel, session, ws, backend, _):
            if backend:
                answer = (await next_message(ws))["item"]
                self.assertEqual(answer["role"], "delegation_output")
                self.assertEqual(answer["content"][0]["text"], "Done")
                self.assertEqual(backend.tools, ["lookup"])
                results = backend.results
                self.assertEqual((await next_message(ws))["type"], "response.create")
            else:
                results = []
                for i in range(len(calls)):
                    item = (await next_message(ws))["item"]
                    self.assertEqual(item["call_id"], f"c{i}")
                    results.append(item["output"]["value"])
                resume = await next_message(ws)
                self.assertEqual(resume["type"], "delegation.response.create")
            self.assertEqual(completed, [("lookup", "London"), ("lookup", "Montreal")])
            decoded = [json.loads(result) for result in results]
            self.assertIn("error", decoded[0])
            self.assertIn("error", decoded[1])
            self.assertIn("Shop unavailable", decoded[2]["error"])
            self.assertEqual(decoded[3:], [{"city": "Montreal"}, {"city": "London"}])
            # A second continuation would arrive before this marker.
            await channel.provider.inject_text(session, "next", role="system", silent=True)
            self.assertEqual((await next_message(ws))["type"], "conversation.item.create")

    async def test_client_hangup_cancels_pending_tool(self):
        await self._check_hangup("CLIENT")

    async def test_hosted_hangup_cancels_pending_tool(self):
        await self._check_hangup("RESPONSES")

    async def _check_hangup(self, mode):
        entered = asyncio.Event()
        cancelled = asyncio.Event()

        async def lookup(name, arguments):
            entered.set()
            try:
                await asyncio.Future()
            except asyncio.CancelledError:
                cancelled.set()
                raise

        calls = [("lookup", {"city": "Montreal"})]
        async with tool_session(mode, calls, lookup) as (channel, session, ws, _, connections):
            await entered.wait()
            await channel.end_session(session)
            await cancelled.wait()
            await ws.wait_closed()

            # An old callback must not answer a new request, even if every ID matches.
            p = channel.provider
            new = VoiceSession(session.id, "r", "caller", "voice")
            pending = asyncio.Queue()
            client = mode == "CLIENT"
            if client:
                p.on_delegation(lambda s, did, target: pending.put_nowait(s))
            else:
                p.on_tool_call(lambda s, cid, name, args: pending.put_nowait(s))
            async with asyncio.TaskGroup() as tasks:
                start = tasks.create_task(
                    p.connect(new, input_sample_rate=24000, tools=None if client else [LOOKUP])
                )
                other = await connections.get()
                await other.recv()
                await emit(other, "session.created", session={"id": "remote"})
                await start
            await delegate(other, mode, calls)
            self.assertIs(await pending.get(), new)
            if client:
                await p.submit_delegation_output(session, "d", "late", spoken=True)
                await p.submit_delegation_output(new, "d", "fresh", spoken=True)
                self.assertEqual((await next_message(other))["item"]["content"][0]["text"], "fresh")
                resume = "response.create"
            else:
                await p.submit_tool_result(session, "c0", "late")
                await p.submit_tool_result(new, "c0", "fresh")
                self.assertEqual((await next_message(other))["item"]["output"]["value"], "fresh")
                resume = "delegation.response.create"
            self.assertEqual((await next_message(other))["type"], resume)
            await p.disconnect(new)

    async def test_hosted_call_and_cancellation(self):
        async with peer("RESPONSES", web_search=True, responses_instructions="Check orders") as (
            p,
            connections,
        ):
            self.assertFalse(p.supports_integrator_delegation)
            self.assertTrue(p.supports_tools)
            session = VoiceSession("s", "room", "person", "voice")
            events = asyncio.Queue()
            p.on_delegation(lambda _, did, target: events.put_nowait((did, target)))
            p.on_tool_call(lambda _, cid, name, args: events.put_nowait((cid, name, args)))
            p.on_tool_call_cancelled(lambda _, ids: events.put_nowait(ids))
            async with asyncio.TaskGroup() as tasks:
                start = tasks.create_task(
                    p.connect(session, input_sample_rate=24000, tools=[{"name": "lookup"}])
                )
                ws = await connections.get()
                hello = json.loads(await ws.recv())
                hosted = hello["session"]["delegation"]["responses"]
                self.assertEqual(hosted["instructions"], "Check orders")
                self.assertEqual(hosted["model"], "muse-ember-1.1")
                self.assertEqual(hosted["tools"][1], {"type": "web_search"})
                await emit(ws, "session.created", session={"id": "remote"})
                await start
                await emit(ws, "conversation.delegation.created", delegation_id="d")
                self.assertEqual(await events.get(), ("d", "hosted"))
                await emit(
                    ws,
                    "delegation.tool_call",
                    delegation_id="d",
                    call_id="c",
                    name="lookup",
                    arguments='{"city":"London"}',
                )
                await emit(ws, "delegation.response.done", delegation_id="d", status="completed")
                self.assertEqual(await events.get(), ("c", "lookup", {"city": "London"}))
                await emit(ws, "delegation.response.done", delegation_id="d", status="superseded")
                self.assertEqual(await events.get(), ["c"])
                await p.submit_tool_result(session, "c", "late")
                await p.inject_text(session, "next", role="system", silent=True)
                self.assertEqual((await next_message(ws))["type"], "conversation.item.create")
