"""Exercise provider discovery through the installed extension and loopback APIs."""

from __future__ import annotations

import json
import unittest

from fake_endpoint import EVENT_STREAM, JSON, Fake, Whole
from roomkit.providers.ai import AIContext, AIMessage
from roomkit_providers.llm.anthropic import Anthropic, AnthropicConfig
from roomkit_providers.llm.mistral import Mistral, MistralConfig
from roomkit_providers.llm.ollama import Ollama, OllamaConfig
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig
from roomkit_providers.llm.openrouter import OpenRouter, OpenRouterConfig

KEY = "placeholder-not-a-key"


def page(*models: dict) -> Whole:
    return Whole(200, JSON, json.dumps({"data": models}).encode())


class DiscoveryTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.fake = await self.enterAsyncContext(Fake())
        self.base = f"http://127.0.0.1:{self.fake.port}"

    async def test_mistral_offline_and_live_views_remain_separate(self):
        cards = {m.id: m for m in Mistral.available_models()}
        for family in ("nano", "flash"):
            card = cards[f"mistral-5-{family}"]
            self.assertEqual(card.context_window, 1_048_576)
            self.assertTrue(card.supports_vision)
            self.assertIn("tools", card.capabilities)
            self.assertEqual(card.pricing, cards[f"mistral-5-0-{family}"].pricing)
        provider = Mistral(
            MistralConfig(api_key=KEY, server_url=self.base, model="mistral-5-flash")
        )
        self.addAsyncCleanup(provider.close)
        self.assertEqual(provider.catalog_entry(), cards["mistral-5-flash"])
        self.assertFalse(self.fake.seen)
        self.fake.answer(
            page(
                {
                    "id": "future",
                    "name": "New",
                    "max_context_length": 65536,
                    "capabilities": {"vision": True, "function_calling": True},
                },
                {
                    "id": "mistral-5-flash",
                    "max_context_length": 8192,
                    "capabilities": {"vision": False},
                },
            )
        )
        future, limited = await provider.list_models()
        self.assertEqual(
            (future.id, future.display_name, future.context_window), ("future", "New", 65536)
        )
        self.assertTrue(future.supports_vision)
        self.assertIn("tools", future.capabilities)
        self.assertIsNone(future.pricing)
        self.assertEqual(limited.context_window, 8192)
        self.assertIs(limited.supports_vision, False)
        self.assertEqual(limited.pricing, cards[limited.id].pricing)
        self.assertEqual(provider.catalog_entry(), cards[limited.id])
        self.assertEqual([r.target for r in self.fake.seen], ["/v1/models"])

    async def test_mistral_5_preserves_the_requested_id_and_reasoning_effort(self):
        for name, effort, expected in [
            ("mistral-5-nano", "none", "low"),
            ("mistral-5-nano", "medium", "low"),
            ("mistral-5-0-flash", "xhigh", "high"),
            ("mistral-5-0-flash", "max", "max"),
            ("mistral-5-flash", "high", "high"),
            ("mistral-5-0-nano", None, None),
            ("mistral-5-private", "none", "none"),
            ("mistral-5-private", "medium", "medium"),
        ]:
            provider = Mistral(
                MistralConfig(
                    api_key=KEY, server_url=self.base, model=name, reasoning_effort=effort
                )
            )
            self.addAsyncCleanup(provider.close)
            event = {
                "id": "1",
                "model": name,
                "created": 1,
                "object": "chat.completion.chunk",
                "choices": [
                    {
                        "index": 0,
                        "delta": {"role": "assistant", "content": "OK"},
                        "finish_reason": "stop",
                    }
                ],
            }
            self.fake.answer(
                Whole(200, EVENT_STREAM, f"data: {json.dumps(event)}\n\ndata: [DONE]\n\n".encode())
            )
            answer = await provider.generate(
                AIContext(messages=[AIMessage(role="user", content="Hi")])
            )
            self.assertEqual(answer.content, "OK")
            request = json.loads(self.fake.seen[-1].body)
            self.assertEqual((request["model"], request.get("reasoning_effort")), (name, expected))

    async def test_openai_compatible_server_and_openrouter(self):
        for cls, config in [(OpenAI, OpenAIConfig), (OpenRouter, OpenRouterConfig)]:
            provider = cls(config(api_key=KEY, base_url=self.base, model="future"))
            self.addAsyncCleanup(provider.close)
            self.fake.answer(
                page(
                    {
                        "id": "future",
                        "name": "Next",
                        "max_model_len": 524288,
                        "architecture": {"input_modalities": ["text", "image"]},
                        "supported_parameters": ["tools", "reasoning", "responses_only"],
                    },
                    {"id": "bare"},
                )
            )
            future, bare = await provider.list_models()
            self.assertEqual((future.display_name, future.context_window), ("Next", 524288))
            self.assertTrue(future.supports_vision)
            self.assertNotIn("responses_only", future.capabilities)
            if cls is OpenRouter:
                self.assertEqual(future.capabilities, ["tools", "thinking"])
            self.assertIsNone(bare.supports_vision)
            self.assertIsNone(bare.context_window)

    async def test_anthropic_uses_input_limit_and_explicit_image_support(self):
        provider = Anthropic(AnthropicConfig(api_key=KEY, base_url=self.base, model="future"))
        self.addAsyncCleanup(provider.close)
        self.fake.answer(
            page(
                {
                    "id": "next",
                    "max_input_tokens": 9000,
                    "max_tokens": 400,
                    "capabilities": {"image_input": {"supported": False}},
                }
            )
        )
        (model,) = await provider.list_models()
        self.assertEqual(model.context_window, 9000)
        self.assertIs(model.supports_vision, False)

    async def test_ollama_reuses_the_show_request_and_selects_the_model_architecture(self):
        provider = Ollama(OllamaConfig(host=self.base))
        self.addAsyncCleanup(provider.close)
        details = {
            "capabilities": ["completion", "vision"],
            "model_info": {
                "general.architecture": "future",
                "encoder.context_length": 4096,
                "future.context_length": 16384,
            },
        }
        self.fake.answer(
            Whole(200, JSON, b'{"models":[{"model":"future:latest"}]}'),
            Whole(200, JSON, json.dumps(details).encode()),
        )
        (model,) = await provider.list_models()
        self.assertTrue(model.supports_vision)
        self.assertEqual(model.context_window, 16384)
        self.assertEqual([r.target for r in self.fake.seen], ["/api/tags", "/api/show"])
