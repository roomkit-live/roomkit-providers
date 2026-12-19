"""Vercel AI Gateway and Bedrock Runtime through their public RoomKit providers."""

from __future__ import annotations

import json
import unittest

from fake_endpoint import EVENT_STREAM, JSON, Fake, Reads, Whole
from fake_openai import call_events, completion, events
from pydantic import ValidationError
from roomkit.providers.ai import AIContext, AIMessage, AITool, ProviderError, StreamToolCall
from roomkit_providers.llm.bedrock import Bedrock, BedrockConfig
from roomkit_providers.llm.vercel import Vercel, VercelConfig

KEY = "placeholder-not-a-key"
VERCEL = "amazon/ergo-1.0"
GLOBAL = "global.amazon.ergo-1.0"
HELLO = AIContext(messages=[AIMessage(role="user", content="Hello")])


class GatewayTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.fake = await Fake().start()
        self.addAsyncCleanup(self.fake.stop)
        self.url = f"http://127.0.0.1:{self.fake.port}"

    async def test_both_routes_send_ergo_and_stream_tool_calls(self) -> None:
        for cls, config, path, model, label in (
            (Vercel, VercelConfig, "/v1", VERCEL, "vercel"),
            (Bedrock, BedrockConfig, "/openai/v1", GLOBAL, "bedrock"),
        ):
            options = {"region": "us-west-2"} if cls is Bedrock else {"only": ["bedrock"]}
            settings = config(api_key=KEY, model=model, base_url=self.url + path, **options)
            provider = cls(settings)
            self.addAsyncCleanup(provider.close)
            self.assertNotIn(KEY, repr(settings))
            self.assertNotIn(KEY, settings.model_dump_json())
            self.assertEqual(provider.name, label)
            self.assertEqual(provider.model_name, model)
            self.assertFalse(provider.supports_vision)
            self.assertEqual(provider.catalog_entry().context_window, 1048576)
            self.fake.answer(
                Whole(200, JSON, completion("Hello!", model)),
                Reads(200, EVENT_STREAM, events("Hel", "lo!", model=model)),
                Reads(200, EVENT_STREAM, call_events("lookup", '{"id": 4}', model)),
            )
            self.assertEqual((await provider.generate(HELLO)).content, "Hello!")
            self.assertEqual([s async for s in provider.generate_stream(HELLO)], ["Hel", "lo!"])
            tool = AITool(name="lookup", description="Find an item", parameters={"type": "object"})
            turn = HELLO.model_copy(update={"tools": [tool], "reasoning_effort": "none"})
            calls = [
                e
                async for e in provider.generate_structured_stream(turn)
                if isinstance(e, StreamToolCall)
            ]
            self.assertEqual([(c.name, c.arguments) for c in calls], [("lookup", {"id": 4})])
            for seen in self.fake.seen[-3:]:
                self.assertEqual(seen.target, path + "/chat/completions")
                self.assertEqual(seen.headers["authorization"], f"Bearer {KEY}")
                body = json.loads(seen.body)
                self.assertEqual(body["model"], model)
                self.assertEqual(body["max_completion_tokens"], 8192)
                if cls is Vercel:
                    self.assertEqual(body["providerOptions"]["gateway"]["only"], ["bedrock"])
                else:
                    self.assertNotIn("providerOptions", body)
            self.assertEqual(body["tools"][0]["function"]["name"], "lookup")
            self.assertEqual(body["reasoning_effort"], "low")
            self.assertTrue(body["stream_options"]["include_usage"])

    async def test_vercel_merges_routing_and_lists_live_models(self) -> None:
        options = {"gateway": {"tags": ["agent"]}, "other": {"option": True}}
        provider = Vercel(
            VercelConfig(
                api_key=KEY,
                base_url=self.url + "/v1",
                model="other/model",
                only=["primary", "second"],
                order=["second"],
                extra_body={"providerOptions": options, "top_p": 0.9},
                max_tokens=128,
            )
        )
        self.addAsyncCleanup(provider.close)
        listing = {
            "data": [
                {"id": VERCEL},
                {
                    "id": "other/model",
                    "type": "language",
                    "context_window": 4096,
                    "tags": ["tool-use", "vision", "reasoning", "ignored"],
                },
                {"id": "other/embed", "type": "embedding"},
            ]
        }
        self.fake.answer(
            Whole(200, JSON, completion("Hi")), Whole(200, JSON, json.dumps(listing).encode())
        )
        await provider.generate(HELLO)
        models = await provider.list_models()
        self.assertEqual(
            [(m.id, m.context_window) for m in models],
            [
                (VERCEL, 1048576),
                ("other/model", 4096),
            ],
        )
        self.assertTrue(models[1].supports_vision)
        self.assertEqual(list(models[1].capabilities), ["tools", "thinking"])
        chat, listed = self.fake.seen
        self.assertEqual((listed.method, listed.target), ("GET", "/v1/models"))
        body = json.loads(chat.body)
        self.assertEqual(body["max_tokens"], 128)
        self.assertEqual(body["top_p"], 0.9)
        self.assertEqual(body["providerOptions"]["other"], options["other"])
        self.assertEqual(
            body["providerOptions"]["gateway"],
            {
                "tags": ["agent"],
                "only": ["primary", "second"],
                "order": ["second"],
            },
        )

    async def test_bedrock_lists_profiles_offline_and_refreshes_bearer(self) -> None:
        tokens = iter(("placeholder-token-first", "placeholder-token-second"))

        async def token() -> str:
            return next(tokens)

        provider = Bedrock(
            BedrockConfig(
                region="us-east-1",
                base_url=self.url + "/openai/v1",
                token_source=token,
                model="us.amazon.ergo-1.0",
                max_tokens=None,
            )
        )
        self.addAsyncCleanup(provider.close)
        models = await provider.list_models()
        self.assertIn(GLOBAL, [m.id for m in models])
        self.assertIn(provider.model_name, [m.id for m in models])
        self.assertFalse(self.fake.seen)
        self.fake.answer(Whole(200, JSON, completion("Hello")), Whole(200, JSON, completion("Hi")))
        await provider.generate(HELLO)
        await provider.generate(HELLO)
        first, second = self.fake.seen
        self.assertEqual(first.headers["authorization"], "Bearer placeholder-token-first")
        self.assertEqual(second.headers["authorization"], "Bearer placeholder-token-second")
        self.assertNotIn("max_completion_tokens", json.loads(first.body))

    async def test_failures_keep_the_vendor_and_mask_the_key(self) -> None:
        for cls, config, label in (
            (Bedrock, BedrockConfig(api_key=KEY, region="us-west-2", model=GLOBAL), "bedrock"),
            (Vercel, VercelConfig(api_key=KEY, model=VERCEL), "vercel"),
        ):
            config.base_url = self.url
            provider = cls(config)
            self.addAsyncCleanup(provider.close)
            self.fake.answer(Whole(401, JSON, json.dumps({"error": {"message": KEY}}).encode()))
            with self.assertRaises(ProviderError) as error:
                await provider.generate(HELLO)
            self.assertEqual(error.exception.provider, label)
            self.assertNotIn(KEY, str(error.exception))

    def test_invalid_settings_fail_before_a_request(self) -> None:
        for region in ["", "us-east-1.example", "us-west-2/path", "us-west-2@elsewhere"]:
            with self.assertRaises(ValidationError):
                BedrockConfig(region=region, api_key=KEY, model=GLOBAL)
        with self.assertRaises(ValidationError):
            BedrockConfig(api_key=KEY, model=GLOBAL)
        with self.assertRaises(ValidationError):
            VercelConfig(model=VERCEL)
        with self.assertRaises(ValidationError):
            VercelConfig(api_key=KEY, model=VERCEL, only=[])
        with self.assertRaises(ProviderError):
            Vercel(
                VercelConfig(
                    api_key=KEY,
                    model=VERCEL,
                    only=["bedrock"],
                    extra_body={"providerOptions": {"gateway": "wrong"}},
                )
            )
