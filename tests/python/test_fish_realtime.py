"""A real RoomKit voice channel against a loopback Fish Realtime service."""

import asyncio
import base64
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit.providers.ai import ProviderError
from roomkit.voice import VoiceSession, VoiceSessionState
from roomkit.voice.realtime import MockRealtimeTransport
from roomkit_providers.realtime.fish_audio import FishAudioRealtimeConfig, FishAudioRealtimeProvider

KEY = "test-only-private-key"
VOICE = "0123456789abcdef" * 2


@asynccontextmanager
async def peer():
    connections = asyncio.Queue()

    async def listen(ws):
        await connections.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(6), websockets.serve(listen, "127.0.0.1", 0) as server:
        port = server.sockets[0].getsockname()[1]
        config = FishAudioRealtimeConfig(
            api_key=KEY, base_url=f"ws://127.0.0.1:{port}/v1/realtime", language="fr-CA"
        )
        provider = FishAudioRealtimeProvider(config)
        try:
            yield provider, connections
        finally:
            await provider.close()


async def send(ws, kind, **fields):
    await ws.send(json.dumps({"type": kind, **fields}))


async def accept(ws):
    await send(ws, "session.created", session={"id": "remote"})
    initial = json.loads(await ws.recv())
    await send(ws, "session.updated", session={"fish": {"language": "fr-CA"}})
    return initial["session"]


class Playback(MockRealtimeTransport):
    def __init__(self):
        super().__init__()
        self.audio = asyncio.Event()
        self.clear = asyncio.Event()

    async def send_audio(self, session, audio):
        await super().send_audio(session, audio)
        if audio:
            self.audio.set()

    async def send_message(self, session, message):
        await super().send_message(session, message)
        if message["type"] == "clear_audio":
            self.clear.set()


class FishRealtimeTests(IsolatedAsyncioTestCase):
    async def test_channel_tool_round_trip_and_interruption(self):
        kit = RoomKit()
        self.addAsyncCleanup(kit.close)
        calls = []
        transport = Playback()

        async def lookup(name, arguments):
            calls.append((name, arguments))
            return "Tuesday"

        async with peer() as (provider, connections):
            channel = RealtimeVoiceChannel(
                "voice",
                provider=provider,
                transport=transport,
                voice=VOICE,
                tools=[
                    {
                        "name": "delivery",
                        "parameters": {"type": "object", "properties": {"id": {"type": "string"}}},
                    }
                ],
                tool_handler=lookup,
            )
            kit.register_channel(channel)
            room = await kit.create_room()
            await kit.attach_channel(room.id, "voice")
            start = asyncio.create_task(
                channel.start_session(
                    room.id,
                    "customer",
                    None,
                    metadata={
                        "provider_config": {
                            "transcription_language": "fr",
                            "thinking": False,
                            "audio_lead_ms": 60,
                        }
                    },
                )
            )
            ws = await connections.get()
            self.assertEqual(ws.request.path, "/v1/realtime?model=realtime-1-mini")
            self.assertEqual(ws.request.headers["Authorization"], f"Bearer {KEY}")
            config = await accept(ws)
            session = await start
            self.assertEqual(session.provider_session_id, "remote")
            self.assertEqual(
                config["fish"], {"language": "fr-CA", "thinking": False, "audio_lead_ms": 60}
            )
            self.assertEqual(config["audio"]["input"]["transcription"], {"language": "fr"})
            self.assertEqual(config["audio"]["input"]["format"]["rate"], 16000)
            self.assertEqual(config["audio"]["output"]["voice"], VOICE)
            self.assertEqual(config["tools"][0]["type"], "function")
            await transport.simulate_client_audio(session, bytes(640))
            frame = json.loads(await ws.recv())
            self.assertEqual(frame["type"], "input_audio_buffer.append")
            self.assertEqual(base64.b64decode(frame["audio"]), bytes(640))
            await send(ws, "input_audio_buffer.speech_started")
            await transport.clear.wait()
            transport.clear.clear()
            await send(ws, "input_audio_buffer.speech_stopped")
            await send(ws, "response.created")
            args = '{"id":"1042"}'
            await send(
                ws,
                "response.function_call_arguments.done",
                name="delivery",
                call_id="c1",
                arguments=args,
            )
            await send(
                ws,
                "response.output_item.done",
                item={
                    "type": "function_call",
                    "call_id": "c1",
                    "name": "delivery",
                    "arguments": args,
                    "status": "completed",
                },
            )
            await send(ws, "response.done", response={"status": "completed"})
            self.assertEqual(
                json.loads(await ws.recv()),
                {
                    "type": "conversation.item.create",
                    "item": {"type": "function_call_output", "call_id": "c1", "output": "Tuesday"},
                },
            )
            self.assertEqual(calls, [("delivery", {"id": "1042"})])
            await send(ws, "response.created")
            await send(ws, "response.output_audio.delta", delta="AQACAA==")
            await transport.audio.wait()
            self.assertIn((session.id, b"\1\0\2\0"), transport.sent_audio)
            await send(ws, "input_audio_buffer.speech_started")
            await send(ws, "response.done", response={"status": "cancelled"})
            await transport.clear.wait()
            await channel.end_session(session)
            await ws.wait_closed()
            self.assertEqual(session.state, VoiceSessionState.ENDED)

    async def test_reconfigure_without_losing_session_and_disconnect_from_callback(self):
        async with peer() as (provider, connections):
            s = VoiceSession("s", "room", "caller", "voice")
            start = asyncio.create_task(provider.connect(s))
            ws = await connections.get()
            await accept(ws)
            await start
            patch = asyncio.create_task(provider.reconfigure(s, system_prompt="Welcome", tools=[]))
            update = json.loads(await ws.recv())
            self.assertEqual(
                update["session"], {"type": "realtime", "instructions": "Welcome", "tools": []}
            )
            self.assertFalse(patch.done())
            await send(ws, "session.updated")
            await patch
            result = await provider.inject_text(s, "Hello")
            self.assertEqual(result.status, "sent")
            self.assertEqual(json.loads(await ws.recv())["item"]["role"], "user")
            self.assertEqual(json.loads(await ws.recv()), {"type": "response.create"})
            closed = asyncio.Event()

            async def callback(session):
                await provider.disconnect(session)
                closed.set()

            provider.on_response_end(callback)
            await send(ws, "response.created")
            await send(ws, "response.done", response={"status": "completed"})
            await closed.wait()
            await ws.wait_closed()
            self.assertEqual((await provider.inject_text(s, "Hello")).status, "not_sent")

    async def test_refused_update_preserves_call_until_peer_hangs_up(self):
        async with peer() as (provider, connections):
            session = VoiceSession("s", "room", "caller", "voice")
            errors = asyncio.Queue()
            provider.on_error(lambda s, code, message: errors.put_nowait((code, message)))
            start = asyncio.create_task(provider.connect(session))
            ws = await connections.get()
            await accept(ws)
            await start
            patch = asyncio.create_task(provider.reconfigure(session, system_prompt="Welcome"))
            update = json.loads(await ws.recv())
            await send(
                ws,
                "error",
                error={"code": "invalid_request", "message": KEY, "event_id": update["event_id"]},
            )
            with self.assertRaises(ProviderError) as caught:
                await patch
            self.assertNotIn(KEY, str(caught.exception))
            code, message = await errors.get()
            self.assertEqual(code, "invalid_request")
            self.assertNotIn(KEY, message)
            self.assertEqual(session.state, VoiceSessionState.ACTIVE)
            await provider.send_audio(session, bytes(640))
            self.assertEqual(json.loads(await ws.recv())["type"], "input_audio_buffer.append")
            await ws.close()
            self.assertEqual((await errors.get())[0], "connection_closed")
            self.assertEqual(session.state, VoiceSessionState.ENDED)

    async def _fill_audio_queue(self, provider, connections):
        session = VoiceSession("slow", "room", "caller", "voice")
        entered, resume = asyncio.Event(), asyncio.Event()

        async def hold(_):
            entered.set()
            await resume.wait()

        provider.on_speech_start(hold)
        start = asyncio.create_task(provider.connect(session))
        ws = await connections.get()
        await accept(ws)
        await start
        await send(ws, "input_audio_buffer.speech_started")
        await entered.wait()
        for _ in range(64):
            await send(ws, "response.output_audio.delta", delta="AQACAA==")
        return session, ws, resume

    async def _sync_wire(self, provider, session, ws):
        # The socket must process the preceding frames before we release Python.
        patch = asyncio.create_task(provider.reconfigure(session, system_prompt="Test"))
        self.assertEqual(json.loads(await ws.recv())["type"], "session.update")
        await send(ws, "session.updated")
        await patch

    async def test_errors_keep_their_place_behind_a_full_audio_queue(self):
        async with peer() as (provider, connections):
            delivered = asyncio.Event()
            events = []
            provider.on_audio(lambda _, pcm: events.append(pcm))
            provider.on_error(lambda _, code, message: events.append((code, message)))
            provider.on_response_start(lambda _: delivered.set())
            session, ws, resume = await self._fill_audio_queue(provider, connections)
            for message in ("first", "second"):
                await send(ws, "error", error={"code": "invalid_request", "message": message})
            await send(ws, "response.created")
            await self._sync_wire(provider, session, ws)
            resume.set()
            await delivered.wait()
            self.assertEqual(
                events,
                [base64.b64decode("AQACAA==")] * 64
                + [("invalid_request", "first"), ("invalid_request", "second")],
            )
            self.assertEqual(session.state, VoiceSessionState.ACTIVE)

    async def test_error_burst_reports_overflow_and_preserves_remote_close(self):
        async with peer() as (provider, connections):
            errors = asyncio.Queue()
            provider.on_error(lambda _, code, message: errors.put_nowait((code, message)))
            session, ws, resume = await self._fill_audio_queue(provider, connections)
            for i in range(16):
                await send(ws, "error", error={"code": "invalid_request", "message": str(i)})
            await self._sync_wire(provider, session, ws)
            await ws.close()
            resume.set()
            for i in range(8):
                self.assertEqual(await errors.get(), ("invalid_request", str(i)))
            self.assertEqual((await errors.get())[0], "notification_overflow")
            code, message = await errors.get()
            self.assertEqual(code, "connection_closed")
            self.assertIn("upstream closed", message)
            self.assertEqual(session.state, VoiceSessionState.ENDED)

    async def test_disconnect_while_full_does_not_block_another_caller(self):
        async with peer() as (provider, connections):
            errors = asyncio.Queue()
            provider.on_error(lambda s, code, message: errors.put_nowait((s.id, code)))
            slow, first, _ = await self._fill_audio_queue(provider, connections)
            await send(first, "error", error={"code": "invalid_request"})
            await send(first, "response.created")
            await self._sync_wire(provider, slow, first)
            other = VoiceSession("other", "room", "caller", "voice")
            start = asyncio.create_task(provider.connect(other))
            second = await connections.get()
            await accept(second)
            await start
            await send(second, "error", error={"code": "before"})
            self.assertEqual(await errors.get(), ("other", "before"))
            await provider.disconnect(slow)
            await first.wait_closed()
            self.assertEqual(slow.state, VoiceSessionState.ENDED)
            await send(second, "error", error={"code": "after"})
            self.assertEqual(await errors.get(), ("other", "after"))
            self.assertEqual(other.state, VoiceSessionState.ACTIVE)

    async def test_simultaneous_callers_can_use_the_same_tool_id(self):
        async with peer() as (provider, connections):
            tools = asyncio.Queue()
            abandoned = asyncio.Queue()
            provider.on_tool_call(lambda s, *args: tools.put_nowait(s.id))
            provider.on_tool_call_cancelled(lambda s, ids: abandoned.put_nowait((s.id, ids)))
            calls = []
            for caller in ("one", "two"):
                session = VoiceSession(caller, "room", caller, "voice")
                start = asyncio.create_task(provider.connect(session))
                ws = await connections.get()
                await accept(ws)
                await start
                calls.append((session, ws))
                await send(
                    ws,
                    "response.output_item.done",
                    item={
                        "type": "function_call",
                        "call_id": "same-id",
                        "name": "lookup",
                        "arguments": "{}",
                        "status": "completed",
                    },
                )
                self.assertEqual(await tools.get(), caller)
            (first, first_ws), (second, second_ws) = calls
            await provider.disconnect(first)
            await first_ws.wait_closed()
            self.assertEqual(await abandoned.get(), ("one", ["same-id"]))
            await provider.submit_tool_result(first, "same-id", "stale result")
            await provider.submit_tool_result(second, "same-id", "second result")
            self.assertEqual(json.loads(await second_ws.recv())["item"]["output"], "second result")
            await provider.disconnect(second)
            self.assertTrue(abandoned.empty())

    async def test_refused_before_session_and_key_hygiene(self):
        config = FishAudioRealtimeConfig(api_key=KEY)
        self.assertNotIn(KEY, repr(config))
        self.assertNotIn(KEY, config.model_dump_json())
        async with peer() as (provider, connections):
            s = VoiceSession("s", "room", "caller", "voice")
            start = asyncio.create_task(provider.connect(s))
            ws = await connections.get()
            await ws.recv()
            await send(ws, "error", error={"code": "no_free_session", "message": KEY})
            with self.assertRaises(ProviderError) as caught:
                await start
            self.assertNotIn(KEY, str(caught.exception))
            self.assertIn("no_free_session", str(caught.exception))
            self.assertEqual(s.state, VoiceSessionState.ENDED)
