"""Exercise Prism and PersonaPlex through the public API with local peers."""

import asyncio
import base64
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.providers.ai import ProviderError
from roomkit.voice import VoiceSession
from roomkit_providers.realtime.personaplex import PersonaPlexConfig, PersonaPlexRealtimeProvider
from roomkit_providers.realtime.rime import RimeRealtimeConfig, RimeRealtimeProvider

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


class VoiceTests(IsolatedAsyncioTestCase):
    def setUp(self):
        self.session = VoiceSession("s", "room", "caller", "voice")

    async def test_personaplex_opus_and_text(self):
        async with peer() as (url, clients):
            agent = PersonaPlexRealtimeProvider(
                PersonaPlexConfig(server_url=url, response_end_timeout=0.15)
            )
            audio = asyncio.Queue()
            words = asyncio.Queue()
            agent.on_transcription(lambda _, *args: words.put_nowait(args))
            agent.on_audio(lambda _, data: audio.put_nowait(data))
            async with asyncio.TaskGroup() as tasks:
                connection = tasks.create_task(
                    agent.connect(self.session, input_sample_rate=24000, system_prompt="Ready now")
                )
                ws = await clients.get()
                self.assertIn("voice_prompt=NATF2.pt", ws.request.path)
                self.assertNotIn("seed=", ws.request.path)
                await ws.send(b"\x00")
                self.assertEqual(await ws.recv(), b"\x03\x00")
                await connection
                await agent.send_audio(self.session, b"\x00\x00" * 480)
                data = await ws.recv()
                self.assertTrue(data.startswith(b"\x01OggS"))
                await ws.send(data[:15])
                await ws.send(b"\x01" + data[15:])
                self.assertEqual(len(await audio.get()), 960)
                self.assertFalse(agent.is_responding("s"))
                await ws.send(b"\x02Hi")
                self.assertEqual(await words.get(), ("Hi", "assistant", False))
                self.assertEqual(await words.get(), ("Hi", "assistant", True))
                await agent.interrupt(self.session)
                self.assertEqual(await ws.recv(), b"\x03\x02")
                await agent.disconnect(self.session)

    def test_invalid_configuration(self):
        for options in (
            {"eagerness": "invalid"},
            {"voice_id": "unknown"},
            {"end_of_turn_timeout_ms": 3},
        ):
            with self.assertRaises(ValueError):
                RimeRealtimeConfig(api_key=TOKEN, **options)

    @asynccontextmanager
    async def prism(self):
        async with peer() as (url, clients), asyncio.TaskGroup() as tasks:
            config = RimeRealtimeConfig(api_key=TOKEN, websocket_url=url, timeout_s=1.0)
            agent = RimeRealtimeProvider(config)
            self.assertNotIn(TOKEN, repr(config))
            self.assertEqual(agent.available_models()[0].id, "prism")
            connection = tasks.create_task(agent.connect(self.session, system_prompt="Hello"))
            ws = await clients.get()
            self.assertEqual(ws.request.headers["Authorization"], f"Bearer {TOKEN}")
            await ws.send('{"type":"session.created"}')
            update = await receive(ws)
            self.assertEqual(update["session"]["voice"], "astra")
            self.assertEqual(
                update["session"]["turn_detection"]["prism_end_of_turn_timeout_ms"], 5000
            )
            await ws.send('{"type":"session.updated","session":{"id":"call"}}')
            await connection
            try:
                yield agent, ws, tasks
            finally:
                await agent.disconnect(self.session)

    async def test_prism_terminal_error_releases_session_before_notification(self):
        async with self.prism() as (agent, ws, _):
            errors = asyncio.Queue()
            agent.on_error(lambda session, code, _: errors.put_nowait((session.state.value, code)))
            await ws.send('{"type":"session.idle_timeout"}')
            self.assertEqual(await errors.get(), ("ended", "idle_timeout"))
            await agent.close()
            self.assertTrue(errors.empty())

    async def test_acknowledged_prism_inputs(self):
        async with self.prism() as (agent, ws, tasks):
            await agent.send_audio(self.session, b"\x12\x01")
            while True:
                packet = await receive(ws)
                self.assertEqual(packet["type"], "input_audio_buffer.append")
                samples = base64.b64decode(packet["audio"])
                self.assertEqual(len(samples), 640)
                if samples[:2] == b"\x12\x01":
                    self.assertEqual(samples[2:], bytes(638))
                    break
            with self.assertRaises(ProviderError):
                await agent.send_audio(self.session, b"x")
            await ws.send('{"type":"prism.typed_input.ready"}')
            request = tasks.create_task(agent.inject_text(self.session, "Hello"))
            msg = await command(ws, "response.create")
            self.assertEqual(msg["response"]["prism_input_text"], "Hello")
            await ack(ws, msg, "response.created", response={"id": "r"})
            self.assertEqual((await request).status, "sent")
            await ws.send(
                '{"type":"response.output_item.added","item":{"type":"message","role":"assistant","id":"a"}}'
            )
            audio = asyncio.Queue()
            agent.on_audio(lambda _, data: audio.put_nowait(data))
            await ws.send(
                json.dumps(
                    {"type": "response.audio.delta", "delta": base64.b64encode(bytes(480)).decode()}
                )
            )
            self.assertEqual(await audio.get(), bytes(480))
            truncate = tasks.create_task(agent.truncate_audio(self.session, 250))
            msg = await command(ws, "conversation.item.truncate")
            self.assertEqual(msg["audio_end_ms"], 10)
            self.assertEqual(msg["item_id"], "a")
            await ack(ws, msg, "conversation.item.truncated")
            await truncate
            await agent.interrupt(self.session)
            self.assertEqual((await command(ws, "response.cancel"))["response_id"], "r")
            patch = tasks.create_task(agent.reconfigure(self.session, voice="aurora"))
            msg = await command(ws, "session.update")
            self.assertEqual(msg["session"], {"voice": "aurora"})
            await ack(ws, msg, "session.updated")
            await patch

    async def test_prism_refusal_retires_only_siblings_before_next_result(self):
        await self._check_abandonment(refuse=True)

    async def test_prism_timeout_retires_siblings_even_without_more_input(self):
        await self._check_abandonment(refuse=False)

    async def _check_abandonment(self, *, refuse):
        async with self.prism() as (agent, ws, tasks):
            calls = asyncio.Queue()
            abandoned = asyncio.Queue()
            agent.on_tool_call(lambda _, cid, *_args: calls.put_nowait(cid))
            agent.on_tool_call_cancelled(lambda _, ids: abandoned.put_nowait(ids))
            for cid, parent in [("a", "one"), ("b", "one"), ("c", "two")]:
                await ws.send(
                    json.dumps(
                        {
                            "type": "response.function_call_arguments.done",
                            "response_id": parent,
                            "call_id": cid,
                            "name": "lookup",
                            "arguments": "{}",
                        }
                    )
                )
                self.assertEqual(await calls.get(), cid)

            async def fail():
                with self.assertRaises(ProviderError):
                    await agent.submit_tool_result(self.session, "a", "answer")

            result = tasks.create_task(fail())
            msg = await command(ws, "conversation.item.create")
            if refuse:
                await ws.send(
                    json.dumps(
                        {
                            "type": "error",
                            "error": {"event_id": msg["event_id"], "code": "invalid_event"},
                        }
                    )
                )
            await result
            if refuse:
                await agent.submit_tool_result(self.session, "b", "too late")
            self.assertEqual(await abandoned.get(), ["b"])
            accepted = tasks.create_task(agent.submit_tool_result(self.session, "c", "valid"))
            msg = await command(ws, "conversation.item.create")
            self.assertEqual(msg["item"]["call_id"], "c")
            await ack(ws, msg, "conversation.item.created", item=msg["item"])
            await accepted
            self.assertTrue(abandoned.empty())

    async def test_prism_continues_once_after_all_outputs(self):
        async with self.prism() as (agent, ws, tasks):
            calls = asyncio.Queue()
            transcript = asyncio.Event()

            async def tool(_, *args):
                await transcript.wait()
                calls.put_nowait(args)

            agent.on_tool_call(tool)
            agent.on_transcription(lambda *_: transcript.set())
            await ws.send('{"type":"response.created","response":{"id":"first"}}')
            for call_id in ["a", "b"]:
                await ws.send(
                    json.dumps(
                        {
                            "type": "response.function_call_arguments.done",
                            "response_id": "first",
                            "call_id": call_id,
                            "name": "lookup",
                            "arguments": "{}",
                        }
                    )
                )
            await ws.send('{"type":"response.text.delta","delta":"Checking"}')
            self.assertCountEqual(
                [await calls.get(), await calls.get()], [("a", "lookup", {}), ("b", "lookup", {})]
            )
            await ws.send(
                '{"type":"response.done","response":{"id":"first","usage":{"input_tokens":7,"output_tokens":3,"total_tokens":10}}}'
            )
            for call_id in ["b", "a"]:
                result = tasks.create_task(agent.submit_tool_result(self.session, call_id, "ok"))
                msg = await command(ws, "conversation.item.create")
                self.assertEqual(msg["item"]["call_id"], call_id)
                await ack(ws, msg, "conversation.item.created", item=msg["item"])
                await result
            msg = await command(ws, "response.create")
            self.assertEqual(
                msg["response"]["metadata"],
                {"prism_cause": "tool_continuation", "prism_parent_response_id": "first"},
            )
            self.assertEqual(self.session.last_usage["total_tokens"], 10)
            await ack(ws, msg, "response.created", response={"id": "second"})
            await ws.send('{"type":"response.done","response":{"id":"second"}}')
            await ws.send('{"type":"prism.typed_input.ready"}')
            note = tasks.create_task(agent.inject_text(self.session, "News", silent=True))
            msg = await command(ws, "conversation.item.create")
            await ws.send(
                json.dumps(
                    {
                        "type": "error",
                        "error": {"event_id": msg["event_id"], "code": "instructions_busy"},
                    }
                )
            )
            self.assertTrue((await note).retryable)


async def command(ws, kind):
    while (msg := await receive(ws))["type"] == "input_audio_buffer.append":
        pass
    if msg["type"] != kind:
        raise AssertionError(f"Expected {kind}, received {msg['type']}")
    return msg


async def ack(ws, msg, kind, **data):
    await ws.send(json.dumps(dict(type=kind, prism_request_event_id=msg["event_id"], **data)))
