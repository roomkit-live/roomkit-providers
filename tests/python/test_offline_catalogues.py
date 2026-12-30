"""Model discovery needs no API credentials, network, or SDK data files."""

import unittest
from importlib import import_module

from roomkit_providers.llm.polargrid import PolarGrid


class CatalogueTests(unittest.TestCase):
    def test_chat_and_image_lists_are_populated_and_independent(self):
        for family, clients in (
            (
                "llm",
                (
                    "Anthropic",
                    "Cerebras",
                    "DeepSeek",
                    "Gemini",
                    "Kimi",
                    "Meta",
                    "MiniMax",
                    "Mistral",
                    "Ollama",
                    "OpenAI",
                    "OpenRouter",
                    "PolarGrid",
                    "Qwen",
                    "XAI",
                ),
            ),
            ("image", ("GeminiImage", "MetaImage", "OpenAIImage", "OpenRouterImage", "XAIImage")),
        ):
            for name in clients:
                with self.subTest(provider=name):
                    module = name.removesuffix("Image").lower()
                    client = getattr(import_module(f"roomkit_providers.{family}.{module}"), name)
                    models = client.available_models()
                    self.assertTrue(models)
                    self.assertEqual(len({entry.id for entry in models}), len(models))
                    saved = models.copy()
                    models.clear()
                    self.assertEqual(client.available_models(), saved)

    def test_polargrid_distinguishes_public_pilot_and_speech(self):
        from roomkit_providers._shared import polargrid

        public = {m.id for m in PolarGrid.available_models()}
        pilot = {m.id for m in polargrid.PILOT_MODELS}
        speech = {m.id for m in polargrid.VOICE_MODELS}
        self.assertIn("qwen-3.6-35b-a3b", pilot)
        self.assertIn("whisper-large-v3-turbo", speech)
        self.assertFalse(public & (pilot | speech))
        self.assertEqual(set(polargrid.MODELS_BY_ID), public | pilot)
        self.assertEqual(set(polargrid.CURATED_BY_ID), public | pilot | speech)
        for name, expected in polargrid.REGION_ALIASES.items():
            self.assertEqual(polargrid.resolve_region_id(name.upper()), expected)
            self.assertEqual(polargrid.resolve_region_id(expected.upper()), expected)
        self.assertIsNone(polargrid.resolve_region_id("unknown-edge"))
