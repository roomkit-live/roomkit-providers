"""The configurations of the vendors of OpenAI's wire are RoomKit's: the same
members, the same defaults and the same form, and the same refusal of the
members each vendor's rule makes moot. A provider takes RoomKit's own
configuration in place of the package's. A vendor's provider speaks Chat
Completions with its key: it refuses the Responses API and a source of
tokens, which the configuration takes as RoomKit's does."""

from __future__ import annotations

import unittest

from pydantic import ValidationError
from roomkit.providers.cerebras import CerebrasConfig as RoomKitCerebrasConfig
from roomkit.providers.deepseek import DeepSeekConfig as RoomKitDeepSeekConfig
from roomkit.providers.kimi import KimiConfig as RoomKitKimiConfig
from roomkit.providers.litellm import LiteLLMConfig as RoomKitLiteLLMConfig
from roomkit.providers.meta import MetaConfig as RoomKitMetaConfig
from roomkit.providers.minimax import MiniMaxConfig as RoomKitMiniMaxConfig
from roomkit.providers.openrouter import OpenRouterConfig as RoomKitOpenRouterConfig
from roomkit.providers.qwen import QwenConfig as RoomKitQwenConfig
from roomkit.providers.xai import XAIConfig as RoomKitXAIConfig
from roomkit_providers.llm.cerebras import Cerebras, CerebrasConfig
from roomkit_providers.llm.deepseek import DeepSeek, DeepSeekConfig
from roomkit_providers.llm.kimi import Kimi, KimiConfig
from roomkit_providers.llm.litellm import LiteLLM, LiteLLMConfig
from roomkit_providers.llm.meta import Meta, MetaConfig
from roomkit_providers.llm.minimax import MiniMax, MiniMaxConfig
from roomkit_providers.llm.openrouter import OpenRouter, OpenRouterConfig
from roomkit_providers.llm.qwen import Qwen, QwenConfig
from roomkit_providers.llm.xai import XAI, XAIConfig

KEY = "placeholder-not-a-key"
NAMESPACE = ("room_tools", "The tools of the room.")


async def a_token() -> str:
    """A host's source of bearer tokens, for a configuration that names
    one."""
    return "placeholder-token-of-a-source"


VENDORS = [
    (DeepSeek, DeepSeekConfig, RoomKitDeepSeekConfig, "deepseek-v4-pro", "DeepSeekAIProvider"),
    (Kimi, KimiConfig, RoomKitKimiConfig, "kimi-k3.1-pro", "kimi"),
    (MiniMax, MiniMaxConfig, RoomKitMiniMaxConfig, "MiniMax-M3", "minimax"),
    (XAI, XAIConfig, RoomKitXAIConfig, "grok-4.7", "XAIAIProvider"),
    (Cerebras, CerebrasConfig, RoomKitCerebrasConfig, "gpt-oss-120b", "cerebras"),
    (Qwen, QwenConfig, RoomKitQwenConfig, "qwen3.7-max", "QwenAIProvider"),
    (Meta, MetaConfig, RoomKitMetaConfig, "muse-spark-1.3", "MetaAIProvider"),
    (
        OpenRouter,
        OpenRouterConfig,
        RoomKitOpenRouterConfig,
        "anthropic/claude-sonnet-5",
        "OpenRouterAIProvider",
    ),
    (LiteLLM, LiteLLMConfig, RoomKitLiteLLMConfig, "claude-sonnet", "LiteLLMAIProvider"),
]
# The vendors whose provider sends reasoning where the vendor reads it, and
# whose configuration takes no thinking field.
NAMING_THEIR_FIELD = {DeepSeekConfig, KimiConfig, MiniMaxConfig, CerebrasConfig}
# The vendor whose model behind a name is unknown, and whose configuration
# says what a turn with tools takes.
SAYING_THE_TOOL_TURN = {LiteLLMConfig}


class VendorConfigTests(unittest.TestCase):
    def test_the_members_and_their_defaults_are_roomkit_s(self) -> None:
        def fields(config: type) -> dict:
            return {
                name: (field.annotation, field.default, field.is_required())
                for name, field in config.model_fields.items()
            }

        for _, config, roomkit, _, _ in VENDORS:
            with self.subTest(config.__name__):
                self.assertEqual(fields(config), fields(roomkit))

    def test_the_settings_of_responses_and_of_a_source_are_read_as_roomkit_s(self) -> None:
        for _, config, roomkit, model, _ in VENDORS:
            taken = [
                {"api_key": KEY, "model": model, "api": "responses"},
                {"api_key": KEY, "model": model, "api": "responses", "tool_namespace": NAMESPACE},
                {"api_key": KEY, "model": model, "token_source": a_token},
            ]
            if config is not LiteLLMConfig:
                taken.append({"model": model, "token_source": a_token})
            for members in taken:
                with self.subTest(config.__name__, members=members):
                    ours, theirs = config(**members), roomkit(**members)
                    self.assertEqual(ours.model_dump(mode="json"), theirs.model_dump(mode="json"))
                    self.assertIs(ours.token_source, theirs.token_source)

    def test_the_settings_of_responses_and_of_a_source_are_refused_as_roomkit_s(self) -> None:
        def refusal(config: type, members: dict) -> list[tuple]:
            with self.assertRaises(ValidationError) as refused:
                config(**members)
            errors = refused.exception.errors()
            return sorted((error["loc"], error["type"], error["msg"]) for error in errors)

        for _, config, roomkit, model, _ in VENDORS:
            refused = [
                {"model": model},
                {"api_key": None, "model": model},
                {"api_key": KEY, "model": model, "api": "chat"},
                {"api_key": KEY, "model": model, "tool_namespace": NAMESPACE},
                {"api_key": KEY, "model": model, "api": "responses", "tool_namespace": ("", "d")},
                {"api_key": KEY, "model": model, "api": "responses", "tool_namespace": ("a b", "")},
                {"api_key": KEY, "model": model, "token_source": "a token"},
            ]
            if config is LiteLLMConfig:
                # Its key is required, a source beside it or not.
                refused.append({"model": model, "token_source": a_token})
            for members in refused:
                with self.subTest(config.__name__, members=members):
                    self.assertEqual(refusal(config, members), refusal(roomkit, members))

    def test_a_provider_refuses_the_responses_api_and_a_source_of_tokens(self) -> None:
        for provider, config, roomkit, model, _ in VENDORS:
            refused = {
                "api": {"api_key": KEY, "model": model, "api": "responses"},
                "namespace": {
                    "api_key": KEY,
                    "model": model,
                    "api": "responses",
                    "tool_namespace": NAMESPACE,
                },
                "source": {"api_key": KEY, "model": model, "token_source": a_token},
            }
            for case, members in refused.items():
                for configured in (config, roomkit):
                    with self.subTest(provider.__name__, case=case, of=configured.__module__):
                        with self.assertRaises(ValueError) as failed:
                            provider(configured(**members))
                        said = str(failed.exception)
                        self.assertIn(
                            "speaks Chat Completions only" if case != "source" else "token_source",
                            said,
                        )
                        self.assertNotIn(KEY, said)

    def test_the_form_is_roomkit_s(self) -> None:
        for _, config, roomkit, model, _ in VENDORS:
            with self.subTest(config.__name__):
                ours = config(api_key=KEY, model=model).model_dump(mode="json")
                theirs = roomkit(api_key=KEY, model=model).model_dump(mode="json")
                self.assertEqual(list(ours), list(theirs))
                self.assertEqual(ours, theirs)

    def test_the_members_the_vendor_s_rule_decides_are_refused(self) -> None:
        for _, config, _, model, _ in VENDORS:
            decided = []
            if config not in SAYING_THE_TOOL_TURN:
                decided.append(("supports_reasoning_effort_with_tools", True))
            if config in NAMING_THEIR_FIELD:
                decided.append(("thinking_field", "reasoning_content"))
            for member, value in decided:
                with self.subTest(config.__name__, member=member):
                    with self.assertRaises(ValidationError) as refused:
                        config(api_key=KEY, model=model, **{member: value})
                    self.assertIn(f"{config.__name__} takes no {member}", str(refused.exception))
                    self.assertNotIn(KEY, str(refused.exception))

    def test_a_provider_takes_roomkit_s_configuration_and_names_itself_as_roomkit(self) -> None:
        for provider, config, roomkit, model, recorded in VENDORS:
            with self.subTest(provider.__name__):
                built = provider(roomkit(api_key=KEY, model=model))
                self.assertEqual(built.name, recorded)
                self.assertEqual(built.model_name, model)
                ours = provider(config(api_key=KEY, model=model))
                self.assertEqual(ours.supports_vision, built.supports_vision)

    def test_a_thinking_field_is_taken_where_roomkit_s_configuration_takes_one(self) -> None:
        for _, config, roomkit, model, _ in VENDORS:
            if config in NAMING_THEIR_FIELD:
                continue
            with self.subTest(config.__name__):
                stated = {"api_key": KEY, "model": model, "thinking_field": "reasoning"}
                ours = config(**stated).model_dump(mode="json")
                self.assertEqual(ours, roomkit(**stated).model_dump(mode="json"))

    def test_the_tool_turn_setting_is_taken_where_roomkit_s_configuration_takes_it(
        self,
    ) -> None:
        for _, config, roomkit, model, _ in VENDORS:
            if config not in SAYING_THE_TOOL_TURN:
                continue
            for stated in (True, False):
                with self.subTest(config.__name__, stated=stated):
                    given = {
                        "api_key": KEY,
                        "model": model,
                        "supports_reasoning_effort_with_tools": stated,
                    }
                    ours = config(**given).model_dump(mode="json")
                    self.assertEqual(ours, roomkit(**given).model_dump(mode="json"))

    def test_openrouter_s_attribution_is_roomkit_s(self) -> None:
        given = {"api_key": KEY, "model": "m", "site_url": "https://app.example", "app_name": "App"}
        ours = OpenRouterConfig(**given).model_dump(mode="json")
        self.assertEqual(ours, RoomKitOpenRouterConfig(**given).model_dump(mode="json"))

    def test_a_model_left_out_is_roomkit_s_default(self) -> None:
        for config, roomkit in ((XAIConfig, RoomKitXAIConfig), (MetaConfig, RoomKitMetaConfig)):
            with self.subTest(config.__name__):
                self.assertEqual(config(api_key=KEY).model, roomkit(api_key=KEY).model)

    def test_a_qwen_model_that_bounds_its_reasoning_has_no_default_bound(self) -> None:
        for model, stated, bound in (
            ("qwen4-max", {}, None),
            ("qwen4-max", {"max_tokens": 1024}, 1024),
            ("qwen3.7-max", {}, 1024),
            ("qwen3.7-max", {"max_tokens": None}, None),
        ):
            with self.subTest(model=model, stated=stated):
                config = QwenConfig(api_key=KEY, model=model, **stated)
                self.assertEqual(config.max_tokens, bound)

    def test_meta_refuses_a_key_no_header_can_carry_without_saying_it(self) -> None:
        key = "sk-secret\u2026"
        for config in (MetaConfig, RoomKitMetaConfig):
            with self.subTest(config.__name__):
                with self.assertRaises(ValidationError) as refused:
                    config(api_key=key)
                self.assertIn("non-ASCII", str(refused.exception))
                self.assertNotIn("sk-secret", str(refused.exception))


if __name__ == "__main__":
    unittest.main()
