"""Run the installed Gemini speech providers against local WebSocket peers."""

import asyncio
import base64
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.voice import VoiceSession, VoiceSessionState
from roomkit_providers.realtime.gemini import GeminiLiveConfig, GeminiLiveProvider

KEY = "test-only-gemini-key"


@asynccontextmanager
async def peer(model, **options):
    connections = asyncio.Queue()

    async def listen(ws):
        await connections.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(8), websockets.serve(listen, "127.0.0.1", 0) as server:
        port = server.sockets[0].getsockname()[1]
        config = GeminiLiveConfig(api_key=KEY, model=model, base_url=f"ws://127.0.0.1:{port}/live")
        provider = GeminiLiveProvider(config)
        session = VoiceSession("s", "room", "caller", "voice")
        async with asyncio.TaskGroup() as tasks:
            start = tasks.create_task(provider.connect(session, **options))
            ws = await connections.get()
            try:
                yield provider, session, ws, start
            finally:
                await provider.close()


async def event(ws):
    """Skip only the silent input that keeps Duplex running during a pause."""
    while True:
        data = json.loads(await ws.recv())
        if data.get("event_type") != "input.audio.append" or any(base64.b64decode(data["data"])):
            return data


class GeminiLiveTests(IsolatedAsyncioTestCase):
    def test_model_and_credentials(self):
        config = GeminiLiveConfig(api_key=KEY)
        self.assertNotIn(KEY, repr(config))
        self.assertNotIn(KEY, config.model_dump_json())
        provider = GeminiLiveProvider(config)
        self.assertEqual(provider.model_name, "gemini-live-1")
        self.assertFalse(provider.full_duplex)
        with self.assertRaises(ValueError):
            GeminiLiveProvider(GeminiLiveConfig(api_key=""))

    async def test_desktop_activity_detection(self):
        options = {
            "silence_duration_ms": 1500,
            "start_of_speech_sensitivity": "START_SENSITIVITY_LOW",
        }
        async with peer("gemini-3.8-live", provider_config=options) as (provider, _, ws, start):
            setup = (await event(ws))["setup"]
            self.assertEqual(
                setup["realtimeInputConfig"]["automaticActivityDetection"],
                {"silenceDurationMs": 1500, "startOfSpeechSensitivity": "START_SENSITIVITY_LOW"},
            )
            self.assertTrue(provider.supports_tool_result_images)
            await ws.send(json.dumps({"setupComplete": {"sessionId": "caller"}}))
            await start

    async def test_manual_activity_brackets_only_local_vad(self):
        for auto in (False, True):
            async with peer("gemini-3.8-live", server_vad=auto) as (provider, session, ws, start):
                setup = (await event(ws))["setup"]
                if auto:
                    self.assertNotIn("realtimeInputConfig", setup)
                else:
                    self.assertEqual(
                        setup["realtimeInputConfig"]["automaticActivityDetection"],
                        {"disabled": True},
                    )
                await ws.send(json.dumps({"setupComplete": {}}))
                await start
                await provider.send_activity_start(session)
                await provider.send_audio(session, b"\x01\x00")
                await provider.send_activity_end(session)
                await provider.send_audio(session, b"\x02\x00")
                if not auto:
                    self.assertEqual((await event(ws))["realtimeInput"], {"activityStart": {}})
                self.assertEqual((await event(ws))["realtimeInput"]["audio"]["data"], "AQA=")
                if not auto:
                    self.assertEqual((await event(ws))["realtimeInput"], {"activityEnd": {}})
                self.assertEqual((await event(ws))["realtimeInput"]["audio"]["data"], "AgA=")

    async def test_live_one_audio_photo_and_cached_usage(self):
        async with peer("gemini-live-1") as (provider, session, ws, start):
            self.assertEqual(ws.request.headers["x-goog-api-key"], KEY)
            self.assertEqual((await event(ws))["setup"]["model"], "models/gemini-live-1")
            await ws.send(json.dumps({"setupComplete": {"sessionId": "live"}}))
            await start
            self.assertEqual(session.provider_session_id, "live")
            await provider.send_audio(session, b"\x01\x00")
            self.assertEqual((await event(ws))["realtimeInput"]["audio"]["data"], "AQA=")
            await provider.inject_image(session, b"png", prompt="What do you see?")
            content = (await event(ws))["clientContent"]
            self.assertEqual(
                content["turns"][0]["parts"],
                [
                    {"text": "What do you see?"},
                    {"inlineData": {"mimeType": "image/png", "data": "cG5n"}},
                ],
            )
            usage = asyncio.Queue()
            provider.on_usage(lambda _, data: usage.put_nowait(data))
            await ws.send(
                json.dumps(
                    {"usageMetadata": {"promptTokenCount": 10, "cachedContentTokenCount": 7}}
                )
            )
            report = await usage.get()
            self.assertEqual(report["input_tokens"], 10)
            self.assertEqual(report["cached_content_token_count"], 7)

    async def test_duplex_audio_tool_error_and_final_usage(self):
        async with peer("models/gemini-live-duplex-1") as (provider, session, ws, start):
            self.assertTrue(provider.full_duplex)
            self.assertEqual(ws.request.headers["x-goog-api-key"], KEY)
            create = await event(ws)
            self.assertEqual(create["event_type"], "interaction.create")
            self.assertEqual(create["model"], "gemini-live-duplex-1")
            self.assertFalse(create["store"])
            await ws.send(json.dumps({"event_type": "interaction.created", "interaction_id": "d"}))
            await start
            self.assertEqual(session.provider_session_id, "d")
            self.assertEqual(session.state, VoiceSessionState.ACTIVE)
            rejected = await provider.inject_text(session, "Hello")
            self.assertEqual(rejected.status, "not_sent")
            self.assertFalse(rejected.retryable)
            await provider.send_audio(session, b"\x01\x00")
            self.assertEqual(await event(ws), {"event_type": "input.audio.append", "data": "AQA="})
            await provider.inject_image(session, b"jpg", "image/jpeg", silent=True)
            self.assertEqual((await event(ws))["event_type"], "input.video.append")
            tools, audio, usage = asyncio.Queue(), asyncio.Queue(), asyncio.Queue()
            provider.on_tool_call(lambda _, cid, *_args: tools.put_nowait(cid))
            provider.on_audio(lambda _, pcm: audio.put_nowait(pcm))
            provider.on_usage(lambda _, data: usage.put_nowait(data))
            await ws.send(
                json.dumps({"event_type": "function_call", "call_id": "x", "name": "weather"})
            )
            self.assertEqual(await tools.get(), "x")
            await ws.send(json.dumps({"event_type": "output.audio.append", "data": "AgA="}))
            self.assertEqual(await audio.get(), b"\x02\x00")
            await provider.submit_tool_error(session, "x", "unavailable")
            answer = await event(ws)
            self.assertEqual(answer["call_id"], "x")
            self.assertTrue(answer["is_error"])
            await ws.send(
                json.dumps(
                    {"event_type": "interaction.status_update", "usage": {"total_audio_seconds": 1}}
                )
            )
            self.assertEqual(await usage.get(), {"total_audio_seconds": 1})
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(provider.disconnect(session))
                self.assertEqual(await event(ws), {"event_type": "interaction.complete"})
                await ws.send(
                    json.dumps(
                        {"event_type": "interaction.completed", "usage": {"total_audio_seconds": 3}}
                    )
                )
            self.assertEqual(await usage.get(), {"total_audio_seconds": 3})
            self.assertEqual(session.last_usage, {"total_audio_seconds": 3})
            self.assertEqual(session.state, VoiceSessionState.ENDED)
