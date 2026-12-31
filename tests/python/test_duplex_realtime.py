"""Wire contracts for Grok Realtime and Qwen Audio Live."""

import asyncio
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.voice import VoiceSession
from roomkit_providers.realtime.qwen import QwenLiveConfig, QwenLiveProvider
from roomkit_providers.realtime.xai import XAIRealtimeConfig, XAIRealtimeProvider

KEY = "local-test-key"


@asynccontextmanager
async def conversation(provider, config, *, options=None, **kwargs):
    clients = asyncio.Queue()

    async def serve(ws):
        await clients.put(ws)
        await ws.wait_closed()

    async with asyncio.timeout(8), websockets.serve(serve, "127.0.0.1", 0) as server:
        url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/voice"
        api = provider(config(api_key=KEY, base_url=url, **kwargs))
        session = VoiceSession("s", "room", "caller", "voice")
        async with asyncio.TaskGroup() as tasks:
            start = tasks.create_task(api.connect(session, **(options or {})))
            ws = await clients.get()
            try:
                setup = json.loads(await ws.recv())
                await ws.send('{"type":"session.updated","session":{"id":"remote"}}')
                await start
                yield api, session, ws, setup["session"]
            finally:
                await ws.close()
                await api.close()


class DuplexTests(IsolatedAsyncioTestCase):
    def test_credentials_settings_and_catalogs(self):
        for settings, provider in (
            (XAIRealtimeConfig, XAIRealtimeProvider),
            (QwenLiveConfig, QwenLiveProvider),
        ):
            config = settings(api_key=KEY)
            self.assertNotIn(KEY, repr(config))
            self.assertNotIn(KEY, config.model_dump_json())
            self.assertTrue(provider.available_voices())
            with self.assertRaises(ValueError):
                provider(settings(api_key=""))
        with self.assertRaises(ValueError):
            QwenLiveConfig(api_key=KEY, turn_gap_s=0)
        with self.assertRaises(ValueError):
            QwenLiveConfig(api_key=KEY, region="invalid")
        for bad in (
            dict(idle_timeout_s=4),
            dict(idle_timeout_s=61),
            dict(wake_threshold=1.1),
            dict(backend_model=" "),
            dict(model="qwen-audio-3.1-live", backend_model=None),
            dict(model="qwen-audio-3.1-live", idle_timeout_s=30),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                QwenLiveConfig(api_key=KEY, **bad)
        self.assertEqual(
            [model.id for model in QwenLiveProvider.available_models()],
            ["qwen-audio-4-live", "qwen-audio-3.1-live"],
        )

    async def test_qwen_4_is_the_default_and_keeps_the_service_policy(self):
        options = {
            "system_prompt": "You are a receptionist.",
            "provider_config": {
                "history": [
                    {"role": "user", "content": "My name is Ada."},
                    {"role": "assistant", "content": "Hello Ada."},
                ]
            },
        }
        async with conversation(
            QwenLiveProvider, QwenLiveConfig, idle_timeout_s=30, options=options
        ) as (api, _, ws, setup):
            self.assertEqual(api.model_name, "qwen-audio-4-live")
            self.assertEqual(ws.request.path, "/voice")
            self.assertNotIn("model", setup)
            self.assertNotIn("turn_detection", setup)
            self.assertEqual(setup["idle_timeout_s"], 30)
            self.assertEqual(setup["wake_policy"], {"type": "speech", "vad_threshold": 0.5})
            self.assertEqual(setup["delegation"]["type"], "responses")
            prompt, policy = setup["instructions"].split("\n\n", 1)
            self.assertEqual(prompt, "You are a receptionist.")
            self.assertIn("delegate", policy.lower())
            self.assertEqual([turn["role"] for turn in setup["input"]], ["user", "assistant"])

    async def test_qwen_4_answers_alone_without_a_backend(self):
        async with conversation(
            QwenLiveProvider, QwenLiveConfig, backend_model=None, delegation_policy=""
        ) as (_, _, _, setup):
            self.assertEqual(setup["delegation"], {"type": "none"})

    async def test_qwen_3_1_keeps_its_own_session(self):
        async with conversation(QwenLiveProvider, QwenLiveConfig, model="qwen-audio-3.1-live") as (
            api,
            _,
            _,
            setup,
        ):
            self.assertEqual(api.model_name, "qwen-audio-3.1-live")
            self.assertEqual(setup["model"], "qwen-audio-4.0-realtime-preview")
            self.assertEqual(setup["turn_detection"]["type"], "duplex")

    async def test_grok_search_and_last_caption(self):
        options = {"tools": [{"type": "x_search"}]}
        async with conversation(XAIRealtimeProvider, XAIRealtimeConfig, options=options) as call:
            api, session, ws, setup = call
            self.assertEqual(setup["tools"], options["tools"])
            self.assertEqual(setup["voice"], "eve")
            text = asyncio.Queue()
            api.on_transcription(lambda _, *args: text.put_nowait(args))
            for caption in ("One", "One", "One two"):
                await ws.send(
                    json.dumps(
                        {
                            "type": "conversation.item.input_audio_transcription.completed",
                            "item_id": "1",
                            "transcript": caption,
                        }
                    )
                )
            self.assertEqual(await text.get(), ("One", "user", False))
            self.assertEqual(await text.get(), (" two", "user", False))
            await api.disconnect(session)
            self.assertEqual(text.get_nowait(), ("One two", "user", True))
            self.assertTrue(text.empty())

    async def test_grok_hangup_keeps_finals_queued_behind_a_slow_callback(self):
        async with conversation(XAIRealtimeProvider, XAIRealtimeConfig) as call:
            api, session, ws, _ = call
            started = asyncio.Event()
            finals = []

            async def caption(_, text, role, done):
                if done:
                    finals.append((text, role))
                else:
                    started.set()
                    await asyncio.Event().wait()

            api.on_transcription(caption)
            for item, text in (("1", "First"), ("2", "Last")):
                await ws.send(
                    json.dumps(
                        {
                            "type": "conversation.item.input_audio_transcription.completed",
                            "item_id": item,
                            "transcript": text,
                        }
                    )
                )
                await started.wait()
            # The peer has read the second item before we request a local hangup.
            await (await ws.ping())
            await api.disconnect(session)
            self.assertEqual(finals, [("First", "user"), ("Last", "user")])

    async def test_qwen_only_frontend_tools_run_and_last_usage_survives_hangup(self):
        async with conversation(
            QwenLiveProvider,
            QwenLiveConfig,
            frontend_tools=True,
            backend_model="backend",
            options={"tools": [{"name": "weather"}], "voice": "yunshu"},
        ) as call:
            api, session, ws, setup = call
            self.assertTrue(api.full_duplex)
            self.assertEqual(setup["delegation"]["responses"]["model"], "backend")
            self.assertEqual(setup["voice"], "yunshu")
            self.assertEqual(setup["tools"][0]["name"], "weather")
            finals = []
            api.on_transcription(
                lambda _, text, role, done: finals.append((text, role)) if done else None
            )
            calls = asyncio.Queue()
            api.on_tool_call(lambda _, *args: calls.put_nowait(args))
            item = {"type": "function_call", "name": "weather", "arguments": "{}"}
            for outer, key in (
                ("response.event", "hosted"),
                ("session.event", "front"),
                ("session.event", "front"),
            ):
                event = {
                    "type": "response.output_item.done",
                    "item": dict(item, id=key, call_id=key),
                }
                await ws.send(json.dumps({"type": outer, "event": event}))
            self.assertEqual(await calls.get(), ("front", "weather", {}))
            await api.submit_tool_result(session, "front", "dry")
            self.assertEqual(json.loads(await ws.recv())["item"]["output"], "dry")
            await api.send_event(session, {"type": "session.custom", "event_id": "mine"})
            self.assertEqual(json.loads(await ws.recv())["event_id"], "mine")
            await api.inject_text(session, "continue")
            self.assertEqual(json.loads(await ws.recv())["item"]["content"][0]["text"], "continue")
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(api.disconnect(session))
                self.assertEqual(json.loads(await ws.recv())["type"], "session.close")
                await ws.send('{"type":"session.input_transcript.delta","delta":"Last words"}')
                await ws.send('{"type":"session.closed","usage":{"seconds":15}}')
            self.assertEqual(session.last_usage["live_seconds"], 15)
            self.assertTrue(calls.empty())
            self.assertEqual(finals, [("Last words", "user")])
