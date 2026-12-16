"""The embedded provider's configuration, platform check and lazy startup."""

import asyncio
import json
import os
import platform
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

from roomkit import (
    AIChannel,
    ChannelCategory,
    InboundMessage,
    RoomKit,
    TextContent,
    WebSocketChannel,
)
from roomkit.models.context import RoomContext
from roomkit.models.room import Room
from roomkit.providers.ai import (
    AIContext,
    AIMessage,
    AIResponse,
    AITool,
    ProviderError,
    StreamThinkingDelta,
)
from roomkit_providers import _native
from roomkit_providers.llm.uzu import ManagedModel, Uzu, UzuConfig

SUPPORTED_HOST = "uzu-vulkan" in _native._engines or (
    sys.platform == "darwin"
    and platform.machine() == "arm64"
    and int(platform.mac_ver()[0].split(".")[0]) >= 27
)


class UzuTests(unittest.IsolatedAsyncioTestCase):
    def test_model_selection(self) -> None:
        models = {model.id for model in Uzu.available_models()}
        self.assertIn(UzuConfig().model, models)
        self.assertIn("trymirai/Qwen4-35B-A3B-M", models)
        self.assertTrue(UzuConfig().persist_kv_cache)
        self.assertTrue(UzuConfig().download_missing)
        self.assertFalse(UzuConfig(download_missing=False).model_dump()["download_missing"])
        config = UzuConfig(persist_kv_cache=False, checkpoint_dir="project-cache")
        self.assertFalse(config.model_dump()["persist_kv_cache"])
        self.assertEqual(config.model_dump()["checkpoint_dir"], "project-cache")
        for values in (
            {"model": "  "},
            {"max_tokens": 0},
            {"context_window": 0},
            {"cache_dir": ""},
            {"checkpoint_dir": "  "},
        ):
            with self.assertRaises(ValueError):
                UzuConfig(**values)

    async def test_cancel_install_waits_for_the_native_lock(self) -> None:
        loop = asyncio.get_running_loop()
        done = loop.create_future()
        transfer = Mock()
        transfer.cancel.side_effect = lambda: loop.call_soon(done.set_result, None)
        client = Uzu.__new__(Uzu)
        client._native = Mock()
        client._native.install_model.return_value = transfer, done
        task = asyncio.create_task(client.install_model("test/chat", "rev"))
        await asyncio.sleep(0)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        transfer.cancel.assert_called_once_with()
        self.assertTrue(done.done())
        self.assertFalse(done.cancelled())

    async def test_immediate_install_reports_final_progress(self) -> None:
        done = asyncio.get_running_loop().create_future()
        done.set_result(None)
        transfer = Mock()
        transfer.progress.return_value = (128, 128)
        client = Uzu.__new__(Uzu)
        client._native = Mock()
        client._native.install_model.return_value = transfer, done
        report = Mock()
        await client.install_model("test/chat", "rev", report)
        report.assert_called_once_with(128, 128)

    async def test_startup_is_lazy_and_unsupported_hosts_fail_at_construction(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            cache = Path(directory, "models")
            config = UzuConfig(cache_dir=str(cache), context_window=8192)
            if SUPPORTED_HOST:
                provider = Uzu(config)
                self.assertEqual(provider.model_name, config.model)
                self.assertEqual(provider.context_window, 8192)
                self.assertTrue(provider.supports_structured_streaming)
                try:
                    tool = AITool(name="test", description="test", parameters={})
                    options = AIContext(
                        metadata={
                            "uzu_sampling": {"top_k": 16, "seed": 42},
                            "api_key": "private-credential",
                            "session": object(),
                        }
                    )
                    payload = json.loads(provider._request(options))
                    self.assertEqual(
                        payload["metadata"], {"uzu_sampling": {"top_k": 16, "seed": 42}}
                    )
                    self.assertTrue(provider.supports_response_schema)
                    self.assertFalse(provider.supports_response_schema_with_tools)
                    with self.assertRaisesRegex(ProviderError, "with tools"):
                        await provider.generate(
                            AIContext(
                                tools=[tool],
                                response_schema={
                                    "type": "object",
                                    "properties": {},
                                    "additionalProperties": False,
                                    "required": [],
                                },
                            )
                        )
                    with self.assertRaisesRegex(ProviderError, "top_p"):
                        await provider.generate(AIContext(metadata={"uzu_sampling": {"top_p": 2}}))
                finally:
                    await provider.close()
                with self.assertRaisesRegex(ProviderError, "closed"):
                    await provider.generate(AIContext())
            else:
                with self.assertRaisesRegex(ProviderError, "Apple Silicon Mac running macOS 27"):
                    Uzu(config)
            self.assertFalse(await asyncio.to_thread(cache.exists))


@unittest.skipUnless(hasattr(_native, "_scripted"), "needs the binding's `testing` feature")
class SessionTests(unittest.IsolatedAsyncioTestCase):
    async def test_session_identity_crosses_without_room_data(self) -> None:
        """The room's id crosses, on any host, and nothing else of the room."""
        provider = Uzu._over(_native._scripted(json.dumps({"responses": []})).provider())
        layout = {"channel": "reader", "start": 3, "end": 12, "sha256": "a" * 64}
        metadata = {"uzu_session_id": "explicit", "capability_prompt": layout}
        context = AIContext(metadata={**metadata, "private": "secret"})
        self.assertEqual(json.loads(provider._request(context))["metadata"], metadata)
        for room_id in ("first-room", "second-room"):
            room = RoomContext(room=Room(id=room_id, metadata={"private": "secret"}))
            asked = json.loads(provider._request(context.model_copy(update={"room": room})))
            self.assertEqual(asked["metadata"], {**metadata, "uzu_session_id": room_id})
            self.assertNotIn("room", asked)
        self.assertEqual(context.metadata["uzu_session_id"], "explicit")


@unittest.skipUnless(hasattr(_native, "_scripted"), "needs the binding's `testing` feature")
class SamplingTests(unittest.IsolatedAsyncioTestCase):
    async def test_of_the_metadata_its_sampling_options_alone_cross(self) -> None:
        """Uzu's sampling options cross with the request, on any host: of
        the metadata, they alone do, beside the key of one request, which
        crosses apart and is written masked."""
        answer = AIResponse(content="Mars").model_dump(
            mode="json", exclude={"tasks", "observations"}
        )
        held = _native._scripted(json.dumps({"responses": [answer, answer]}))
        provider = Uzu._over(held.provider())
        options = {"top_k": 16, "seed": 42}
        context = AIContext(
            metadata={"uzu_sampling": options, "api_key": "placeholder-key", "session": object()}
        )
        await provider.generate(context)
        [event async for event in provider.generate_structured_stream(context)]
        for asked in json.loads(held.asked_json()):
            self.assertEqual(asked["metadata"], {"uzu_sampling": options, "api_key": "**********"})


@unittest.skipUnless(SUPPORTED_HOST, "requires a native Uzu build")
@unittest.skipUnless(os.environ.get("ROOMKIT_UZU_TEST_CACHE"), "requires a cached Qwen3.5-0.8B-M")
class UzuInferenceTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.provider = Uzu(UzuConfig(cache_dir=os.environ["ROOMKIT_UZU_TEST_CACHE"]))
        self.addAsyncCleanup(self.provider.close)

    async def test_model_management_and_explicit_download_policy(self) -> None:
        models = await self.provider.managed_models()
        model = next(m for m in models if m.id == self.provider.model_name)
        self.assertIsInstance(model, ManagedModel)
        self.assertTrue(model.installed)
        report = Mock()
        await self.provider.install_model(model.id, model.revision, report)
        report.assert_called()
        with self.assertRaisesRegex(ProviderError, "changed"):
            await self.provider.remove_model(model.id, "wrong-revision")
        with self.assertRaisesRegex(ProviderError, "changed"):
            await self.provider.install_model(model.id, "wrong-revision")
        info = await self.provider.prepare_model()
        self.assertEqual(info.id, model.id)
        self.assertEqual(info.supports_vision, self.provider.supports_vision)
        missing = next((m for m in models if not m.installed), None)
        if missing:
            other = Uzu(
                UzuConfig(
                    model=missing.id,
                    download_missing=False,
                    cache_dir=os.environ["ROOMKIT_UZU_TEST_CACHE"],
                )
            )
            self.addAsyncCleanup(other.close)
            with self.assertRaisesRegex(ProviderError, "not installed"):
                await other.prepare_model()

    async def test_private_checkpoint_and_live_cache_opt_out(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp, "project", "checkpoints")
            config = UzuConfig(
                cache_dir=os.environ["ROOMKIT_UZU_TEST_CACHE"], checkpoint_dir=str(directory)
            )
            context = AIContext(
                messages=[AIMessage(role="user", content="Remember MARIGOLD. Reply only OK.")],
                temperature=0,
                max_tokens=64,
                reasoning_effort="none",
                metadata={"uzu_session_id": "checkpoint-test"},
            )
            provider = Uzu(config)
            try:
                first = await provider.generate(context)
            finally:
                await provider.close()
            (checkpoint,) = await asyncio.to_thread(lambda: list(directory.glob("*.kv")))
            saved = await asyncio.to_thread(checkpoint.stat)
            context.messages.extend(
                [
                    AIMessage(role="assistant", content=first.content),
                    AIMessage(role="user", content="Which word did I give you?"),
                ]
            )
            disabled = Uzu(config.model_copy(update={"persist_kv_cache": False}))
            try:
                cold = await disabled.generate(context)
                self.assertEqual(cold.usage["cache_read_input_tokens"], 0)
                followup = context.model_copy(
                    update={
                        "messages": [
                            *context.messages,
                            AIMessage(role="assistant", content=cold.content),
                            AIMessage(role="user", content="Repeat it."),
                        ]
                    }
                )
                warm = await disabled.generate(followup)
                self.assertGreater(warm.usage["cache_read_input_tokens"], 0)
            finally:
                await disabled.close()
            after = await asyncio.to_thread(checkpoint.stat)
            self.assertEqual((after.st_ino, after.st_mtime_ns), (saved.st_ino, saved.st_mtime_ns))
            resumed = Uzu(config)
            try:
                restored = await resumed.generate(context)
                self.assertGreater(restored.usage["cache_read_input_tokens"], 0)
            finally:
                await resumed.close()

    async def test_roomkit_executes_the_call_and_returns_its_result(self) -> None:
        received = []
        answers = []

        async def lookup(name, arguments):
            received.append((name, arguments))
            return "Ticket code: CORAL-719"

        async def on_event(_connection, event):
            if isinstance(event.content, TextContent):
                answers.append(event.content.body)

        lookup_ticket = AITool(
            name="lookup_ticket",
            description="Look up the private ticket code for a numeric seat.",
            parameters={
                "type": "object",
                "properties": {"seat": {"type": "integer"}},
                "required": ["seat"],
            },
        )
        kit = RoomKit()
        self.addAsyncCleanup(kit.close)
        customer = WebSocketChannel("customer")
        customer.register_connection("console", on_event, room_id="tickets")
        kit.register_channel(customer)
        kit.register_channel(
            AIChannel(
                "assistant",
                provider=self.provider,
                system_prompt="Look up the requested ticket and report its code.",
                tools=[lookup_ticket],
                tool_handler=lookup,
                temperature=0,
                max_tokens=256,
                max_tool_rounds=3,
            )
        )
        await kit.create_room(room_id="tickets")
        await kit.attach_channel("tickets", "customer")
        await kit.attach_channel("tickets", "assistant", category=ChannelCategory.INTELLIGENCE)
        await kit.process_inbound(
            InboundMessage(
                channel_id="customer",
                sender_id="guest",
                content=TextContent(body="Use lookup_ticket to find the ticket code for seat 7."),
            ),
            room_id="tickets",
        )
        self.assertEqual(received, [("lookup_ticket", {"seat": 7})])
        self.assertTrue(any("CORAL-719" in answer for answer in answers), answers)

    async def test_reasoning_events_schema_and_catalogue(self) -> None:
        model = next(
            m for m in await self.provider.list_models() if m.id == self.provider.model_name
        )
        self.assertFalse(model.supports_vision)
        self.assertFalse(self.provider.supports_vision)
        self.assertIn("tools", model.capabilities)
        self.assertIn("reasoning_toggle", model.capabilities)
        self.assertGreater(model.context_window, 0)
        messages = [AIMessage(role="user", content="What is two plus two?")]
        context = AIContext(
            messages=messages, temperature=0, reasoning_effort="high", max_tokens=32
        )
        events = [event async for event in self.provider.generate_structured_stream(context)]
        self.assertTrue(any(isinstance(e, StreamThinkingDelta) and e.thinking for e in events))
        schema = {
            "type": "object",
            "properties": {"answer": {"type": "integer"}},
            "required": ["answer"],
            "additionalProperties": False,
        }
        answer = await self.provider.generate(
            AIContext(messages=messages, temperature=0, response_schema=schema, max_tokens=64)
        )
        self.assertEqual(json.loads(answer.content), {"answer": 4})

    async def test_seeded_stochastic_sampling(self) -> None:
        options = {
            "seed": 42,
            "top_p": 0.85,
            "top_k": 12,
            "min_p": 0.02,
            "repetition_penalty": 1.05,
        }
        context = AIContext(
            messages=[AIMessage(role="user", content="Name one planet.")],
            temperature=0.65,
            max_tokens=24,
            metadata={"uzu_sampling": options},
        )
        first = await self.provider.generate(context)
        second = await self.provider.generate(context)
        self.assertTrue(first.content.strip())
        self.assertEqual(first.content, second.content)
