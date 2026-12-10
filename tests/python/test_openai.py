"""OpenAI's provider as a RoomKit program holds it: its configuration, what
it says of itself, and its calls against a local fake of the endpoint, in
RoomKit's models and RoomKit's exceptions."""

from __future__ import annotations

import asyncio
import json
import socket
import time
import tomllib
import unittest
from pathlib import Path
from unittest import mock

import roomkit_providers
from fake_endpoint import EVENT_STREAM, JSON, Fake, Reads, Silent, Whole
from fake_openai import call_events, completion, events, local_config, response_events
from pydantic import ValidationError
from roomkit.providers.ai import (
    AIContext,
    AIMessage,
    AIProvider,
    AIResponse,
    AITool,
    ModelInfo,
    ProviderError,
    ResponseSchemaError,
    StreamDone,
    StreamTextDelta,
    StreamThinkingDelta,
    StreamToolCall,
    StreamToolCallDelta,
)
from roomkit.providers.openai import OpenAIAIProvider as RoomKitProvider
from roomkit.providers.openai import OpenAIConfig as RoomKitConfig
from roomkit.telemetry import MockTelemetryProvider
from roomkit_providers import _native
from roomkit_providers.llm import _config
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "crates/roomkit-providers-openai/tests/fixtures"
KEY = "placeholder-not-a-key"
HELLO = AIContext(messages=[AIMessage(role="user", content="Hello")])


async def a_token() -> str:
    """A host's source of bearer tokens, for a configuration that names
    one."""
    return "placeholder-token-of-a-source"


NAMESPACE = ("room_tools", "The tools of the room.")
ORDER = AITool(
    name="lookup_order",
    description="Finds an order by its number.",
    parameters={"type": "object", "properties": {"number": {"type": "string"}}},
)

# Configurations RoomKit's own class takes, as keyword arguments: a model
# profiled on OpenAI's own endpoint, however that endpoint is written, a
# switch stated, another server, values pydantic converts, an argument
# neither class knows.
TAKEN = [
    {"api_key": KEY, "model": "gpt-4o"},
    {"api_key": KEY, "model": "gpt-5.1"},
    {"api_key": KEY, "model": "o3"},
    {"api_key": KEY, "model": "gpt-4.1-mini"},
    {"api_key": KEY, "model": "gpt-5.1", "use_max_completion_tokens": False},
    {"api_key": KEY, "model": "o3", "supports_custom_temperature": True},
    {"api_key": KEY, "model": "gpt-5.1", "base_url": "http://localhost:1/v1"},
    {"api_key": KEY, "model": "gpt-5.1", "base_url": "https://api.openai.com:443/v1"},
    {"api_key": KEY, "model": "gpt-5.1", "base_url": "https://api.openai.com/v2"},
    {"api_key": KEY, "model": "gpt-5.1", "base_url": "https://u:p@api.openai.com/v1"},
    {"api_key": "", "model": "m", "timeout": "45", "max_tokens": "256", "max_retries": 2.0},
    {"api_key": KEY, "model": "m", "max_tokens": None, "include_stream_usage": 0},
    {"api_key": KEY, "model": "m", "default_headers": {"x-team": "a"}, "extra_body": {"top_k": 4}},
    {"api_key": KEY, "model": "m", "reasoning_effort": "low", "thinking_field": "reasoning"},
    {"api_key": KEY, "model": "m", "supports_response_schema": False, "region": "eu"},
    {"api_key": KEY, "model": "m", "api": "chat_completions"},
    {"api_key": KEY, "model": "gpt-5.1", "api": "responses"},
    {"api_key": KEY, "model": "gpt-5.1", "api": "responses", "tool_namespace": NAMESPACE},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ["a-Z_9", ""]},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("n" * 64, "d")},
    {"model": "m", "token_source": a_token},
    {"api_key": None, "model": "m", "token_source": a_token},
    {"api_key": KEY, "model": "m", "token_source": a_token, "api": "responses"},
    {"api_key": KEY, "model": "m", "token_source": None},
]
# OpenAI's own endpoint written with spaces around it: read as RoomKit
# reads it, and no provider is built with it.
SPACED = {"api_key": KEY, "model": "gpt-5.1", "base_url": " HTTPS://Api.OpenAI.com/v1/ "}
# Configurations RoomKit's own class refuses.
REFUSED = [
    {},
    {"api_key": KEY},
    {"api_key": None, "model": "m"},
    {"api_key": KEY, "model": "m", "timeout": "soon"},
    {"api_key": KEY, "model": "m", "max_tokens": 1.5},
    {"api_key": KEY, "model": "m", "use_max_completion_tokens": None},
    {"api_key": KEY, "model": "m", "default_headers": {"x-team": 1}},
    # Neither a key nor a source of tokens.
    {"model": "m"},
    {"model": "m", "token_source": None},
    {"api_key": KEY, "model": "m", "token_source": "a token"},
    {"api_key": KEY, "model": "m", "api": "chat"},
    {"api_key": KEY, "model": "m", "api": None},
    # A namespace on Chat Completions, or one the Responses API does not take.
    {"api_key": KEY, "model": "m", "tool_namespace": NAMESPACE},
    {"api_key": KEY, "model": "m", "api": "chat_completions", "tool_namespace": NAMESPACE},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("", "d")},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("n" * 65, "d")},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("room tools", "d")},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("caf\u00e9", "d")},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("\u0661", "d")},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": ("room",)},
    {"api_key": KEY, "model": "m", "api": "responses", "tool_namespace": "room"},
]


def reasoning_then_text() -> list[bytes]:
    """The reads of a streamed answer that reasons in a field, then says
    "Hello.", then ends."""
    first, *rest = events("Hello.")
    thought = {"index": 0, "delta": {"reasoning_content": "They greet me."}}
    chunk = {"id": "chatcmpl-1", "model": "local-model", "choices": [thought]}
    return [f"data: {json.dumps(chunk)}\n\n".encode(), first, *rest]


class ConfigTests(unittest.TestCase):
    def test_the_fields_and_the_defaults_are_those_of_roomkit_s_configuration(self) -> None:
        def fields(config: type) -> dict:
            return {
                name: (field.annotation, field.default, field.is_required())
                for name, field in config.model_fields.items()
            }

        self.assertEqual(fields(OpenAIConfig), fields(RoomKitConfig))

    def test_a_configuration_is_read_as_roomkit_s_reads_it(self) -> None:
        for members in [*TAKEN, SPACED]:
            with self.subTest(members=members):
                own, roomkit_s = OpenAIConfig(**members), RoomKitConfig(**members)
                self.assertEqual(own.model_dump(), roomkit_s.model_dump())
                self.assertEqual(own.model_dump_json(), roomkit_s.model_dump_json())
                self.assertEqual(own.model_fields_set, roomkit_s.model_fields_set)
                self.assertIs(own.token_source, roomkit_s.token_source)
                keys = (own.api_key, roomkit_s.api_key)
                self.assertEqual(
                    [None if key is None else key.get_secret_value() for key in keys],
                    [None if roomkit_s.api_key is None else members["api_key"]] * 2,
                )

    def test_a_configuration_is_refused_as_roomkit_s_refuses_it(self) -> None:
        # Where, why, and in the same words: a rule of the configuration's
        # own says what RoomKit's says.
        def refusal(config: type, members: dict) -> list[tuple]:
            with self.assertRaises(ValidationError) as refused:
                config(**members)
            errors = refused.exception.errors()
            return sorted((error["loc"], error["type"], error["msg"]) for error in errors)

        for members in REFUSED:
            with self.subTest(members=members):
                self.assertEqual(refusal(OpenAIConfig, members), refusal(RoomKitConfig, members))

    def test_a_configuration_with_neither_a_key_nor_a_source_is_refused_by_its_name(self) -> None:
        for config in (OpenAIConfig, RoomKitConfig):
            with self.subTest(config.__name__):
                with self.assertRaises(ValidationError) as refused:
                    config(model="m")
                (error,) = refused.exception.errors()
                self.assertEqual(error["loc"], ())
                self.assertIn(f"{config.__name__} needs an api_key or a token_source", error["msg"])

    def test_the_source_of_tokens_is_neither_written_nor_shown(self) -> None:
        own = OpenAIConfig(api_key=KEY, model="m", token_source=a_token)
        roomkit_s = RoomKitConfig(api_key=KEY, model="m", token_source=a_token)
        self.assertNotIn("token_source", own.model_dump())
        self.assertNotIn("token_source", own.model_dump_json())
        self.assertNotIn("a_token", repr(own))
        self.assertEqual(
            OpenAIConfig.model_json_schema()["properties"].keys(),
            RoomKitConfig.model_json_schema()["properties"].keys(),
        )
        self.assertEqual(repr(own).count("token_source"), repr(roomkit_s).count("token_source"))

    def test_a_base_url_roomkit_s_configuration_refuses_is_refused_alike(self) -> None:
        forms = json.loads((FIXTURES / "python_config_forms.json").read_text(encoding="utf-8"))
        refused = [url["base_url"] for url in forms["endpoints"] if url["openai"] == "refused"]
        self.assertEqual(len(refused), 4)
        for base_url in refused:
            members = {"api_key": KEY, "model": "gpt-4o", "base_url": base_url}
            with self.subTest(base_url=base_url):
                outcomes = []
                for config in (OpenAIConfig, RoomKitConfig):
                    with self.assertRaises(ValidationError) as failed:
                        config(**members)
                    errors = failed.exception.errors()
                    outcomes.append([(error["loc"], error["type"]) for error in errors])
                self.assertEqual(outcomes[0], outcomes[1])
                # The refusal shows neither the URL nor the key.
                with self.assertRaises(ValidationError) as failed:
                    OpenAIConfig(**members)
                self.assertNotIn(KEY, str(failed.exception))
        taken = [url["base_url"] for url in forms["endpoints"] if url["openai"] != "refused"]
        self.assertGreaterEqual(len(taken), 60)
        for base_url in taken:
            with self.subTest(base_url=base_url):
                OpenAIConfig(api_key=KEY, model="gpt-4o", base_url=base_url)

    def test_a_positional_argument_is_refused(self) -> None:
        with self.assertRaises(TypeError):
            OpenAIConfig(KEY, "gpt-4o")

    def test_repr_shows_no_key_no_header_value_and_no_credentials_of_the_url(self) -> None:
        config = OpenAIConfig(
            api_key=KEY,
            model="gpt-4o",
            base_url="https://team:placeholder-password@llm.example:8443/placeholder-path?t=placeholder-query",
            default_headers={"Authorization": "Basic placeholder-header"},
            extra_body={"session": "placeholder-body", "top_k": 4},
        )
        for shown in (repr(config), str(config)):
            self.assertNotIn(KEY, shown)
            self.assertNotIn("placeholder-password", shown)
            self.assertNotIn("team", shown)
            self.assertNotIn("placeholder-header", shown)
            # A gateway's token rides the path or the query of its URL.
            self.assertNotIn("placeholder-path", shown)
            self.assertNotIn("placeholder-query", shown)
            self.assertNotIn("placeholder-body", shown)
            self.assertIn("https://llm.example:8443", shown)
            self.assertIn("Authorization", shown)
            self.assertIn("session", shown)
        plain = repr(OpenAIConfig(api_key=KEY, model="m", base_url="http://localhost:1/v1"))
        self.assertIn("base_url='http://localhost:1'", plain)
        self.assertIn("base_url=None", repr(OpenAIConfig(api_key=KEY, model="m")))
        unread = repr(OpenAIConfig(api_key=KEY, model="m", base_url="placeholder-path is no URL"))
        self.assertNotIn("placeholder-path", unread)
        # What crosses to the provider is not what is shown.
        self.assertIn("placeholder-header", config.model_dump_json())


class ProviderTests(unittest.TestCase):
    def test_the_provider_is_roomkit_s_and_says_what_roomkit_s_own_says(self) -> None:
        provider = OpenAI(OpenAIConfig(api_key=KEY, model="gpt-4o"))
        self.assertIsInstance(provider, AIProvider)
        said = {
            "name": provider.name,
            "model_name": provider.model_name,
            "supports_vision": provider.supports_vision,
            "supports_streaming": provider.supports_streaming,
            "supports_structured_streaming": provider.supports_structured_streaming,
            "supports_response_schema": provider.supports_response_schema,
            "supports_response_schema_with_tools": provider.supports_response_schema_with_tools,
            "supports_deferred_tools": provider.supports_deferred_tools,
            "context_window": provider.context_window,
        }
        self.assertEqual(
            said,
            {
                "name": "OpenAIAIProvider",
                "model_name": "gpt-4o",
                "supports_vision": True,
                "supports_streaming": True,
                "supports_structured_streaming": True,
                "supports_response_schema": True,
                "supports_response_schema_with_tools": True,
                "supports_deferred_tools": False,
                "context_window": 128000,
            },
        )
        # The name is the one RoomKit's own provider goes by: what RoomKit
        # records under it does not change with the provider.
        self.assertEqual(provider.name, RoomKitProvider.__name__)

    def test_the_catalogue_is_roomkit_s_own_in_roomkit_s_models(self) -> None:
        models = OpenAI.available_models()
        self.assertTrue(all(isinstance(model, ModelInfo) for model in models))
        self.assertEqual(models, RoomKitProvider.available_models())
        provider = OpenAI(OpenAIConfig(api_key=KEY, model="gpt-4o"))
        entry = provider.catalog_entry()
        self.assertEqual(entry, next(model for model in models if model.id == "gpt-4o"))
        # What RoomKit prices a turn with.
        cost = entry.pricing.cost_for({"input_tokens": 1000, "output_tokens": 10})
        self.assertAlmostEqual(cost, 0.0026)
        local = OpenAIConfig(api_key=KEY, model="local-model", base_url="http://localhost:1/v1")
        self.assertIsNone(OpenAI(local).catalog_entry())
        self.assertIsNone(OpenAI(local).context_window)

    def test_roomkit_s_own_configuration_builds_the_same_provider(self) -> None:
        for members in TAKEN:
            with self.subTest(members=members):
                own = OpenAI(OpenAIConfig(**members))
                moved = OpenAI(RoomKitConfig(**members))
                self.assertEqual(
                    (moved.model_name, moved.supports_vision, moved.context_window),
                    (own.model_name, own.supports_vision, own.context_window),
                )

    def test_every_member_of_roomkit_s_configuration_reaches_the_provider(self) -> None:
        # Each member stated otherwise than its default: none is left behind
        # when RoomKit's configuration is taken in place of this module's.
        stated = {
            "api_key": KEY,
            "base_url": "http://127.0.0.1:9/v1",
            "model": "local-model",
            "max_tokens": 256,
            "timeout": 12.5,
            "connect_timeout": 2.5,
            "max_retries": 3,
            "include_stream_usage": False,
            "use_max_completion_tokens": True,
            "supports_custom_temperature": False,
            "reasoning_effort": "low",
            "default_headers": {"X-Team": "a"},
            "extra_body": {"top_k": 4},
            "supports_response_schema": False,
            "supports_response_schema_with_tools": False,
            "supports_reasoning_effort_with_tools": True,
            "thinking_field": "reasoning_content",
            "api": "responses",
            "token_source": a_token,
            "tool_namespace": NAMESPACE,
        }
        self.assertEqual(set(stated), set(RoomKitConfig.model_fields))
        defaults = RoomKitConfig(api_key="", model="m")
        for name, value in stated.items():
            self.assertNotEqual(value, getattr(defaults, name), name)
        crossed = []

        def recording(vendor: str, config_json: str, api_key: object, **sourced: bool) -> object:
            crossed.append((vendor, json.loads(config_json), api_key.get_secret_value(), sourced))
            return build(vendor, config_json, api_key, **sourced)

        build = _native.provider
        with mock.patch.object(_config._native, "provider", recording):
            from_roomkit = OpenAI(RoomKitConfig(**stated))
            own = OpenAI(OpenAIConfig(**stated))
        self.assertEqual(crossed[0], crossed[1])
        vendor, members, key, sourced = crossed[0]
        self.assertEqual((vendor, key, sourced), ("openai", KEY, {"token_source": True}))
        # The source crosses as a flag, and answers each call itself.
        written = {name: value for name, value in stated.items() if name != "token_source"}
        self.assertEqual(
            members, {**written, "api_key": "**********", "tool_namespace": list(NAMESPACE)}
        )
        self.assertIs(from_roomkit._token_source, a_token)
        self.assertIs(own._token_source, a_token)

    def test_a_configuration_with_a_source_and_no_key_crosses_an_empty_key(self) -> None:
        crossed = []

        def recording(vendor: str, config_json: str, api_key: object, **sourced: bool) -> object:
            crossed.append((json.loads(config_json)["api_key"], api_key.get_secret_value()))
            return build(vendor, config_json, api_key, **sourced)

        build = _native.provider
        with mock.patch.object(_config._native, "provider", recording):
            OpenAI(RoomKitConfig(model="m", token_source=a_token))
            OpenAI(OpenAIConfig(model="m", token_source=a_token))
        # An empty key is written empty, and never sent in a token's place.
        self.assertEqual(crossed, [("", "")] * 2)

    def test_another_configuration_is_refused(self) -> None:
        class DerivedConfig(OpenAIConfig):
            region: str = "eu"

        class DerivedRoomKitConfig(RoomKitConfig):
            region: str = "eu"

        refused = (
            DerivedConfig(api_key=KEY, model="m"),
            DerivedRoomKitConfig(api_key=KEY, model="m"),
            {"api_key": KEY, "model": "m"},
        )
        for config in refused:
            with self.assertRaises(TypeError):
                OpenAI(config)

    def test_a_value_the_provider_s_reader_refuses_is_a_value_error(self) -> None:
        # RoomKit's configuration takes a time below zero; no clock counts it.
        config = OpenAIConfig(api_key=KEY, model="m", timeout=-1)
        with self.assertRaises(ValueError) as refused:
            OpenAI(config)
        self.assertNotIn(KEY, str(refused.exception))

    def test_a_provider_that_cannot_be_built_fails_as_roomkit_s_provider_error(self) -> None:
        config = OpenAIConfig(api_key=KEY, model="m", base_url="https://llm.example/v1?route=1")
        with self.assertRaises(ProviderError) as refused:
            OpenAI(config)
        self.assertTrue(refused.exception.before_request)
        self.assertEqual(refused.exception.provider, "openai")
        self.assertNotIn(KEY, str(refused.exception))

    def test_the_version_is_the_project_s(self) -> None:
        project = tomllib.loads((ROOT / "pyproject.toml").read_text())["project"]
        self.assertEqual(roomkit_providers.__version__, project["version"])


class CallTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.fake = await Fake().start()
        self.addAsyncCleanup(self.fake.stop)
        self.telemetry = MockTelemetryProvider()

    def provider(self, **members: object) -> OpenAI:
        provider = OpenAI(OpenAIConfig(**{**local_config(self.fake.port), **members}))
        # As RoomKit's AI channel hands a provider its telemetry.
        provider._telemetry = self.telemetry
        return provider

    def first_tokens(self) -> list[dict]:
        return [m for m in self.telemetry.metrics if m["name"] == "roomkit.llm.ttfb_ms"]

    async def test_a_context_is_answered_with_roomkit_s_response(self) -> None:
        self.fake.answer(Whole(200, JSON, completion("Hello there.")))
        context = AIContext(
            messages=[AIMessage(role="user", content="Hello")],
            system_prompt="You answer in one sentence.",
            # The key a context carries for itself, and what a host left
            # beside it.
            metadata={"api_key": "placeholder-of-one-request", "session": object()},
        )
        response = await self.provider().generate(context)
        self.assertIsInstance(response, AIResponse)
        self.assertEqual(
            (response.content, response.finish_reason, response.usage),
            ("Hello there.", "stop", {"input_tokens": 12, "output_tokens": 5}),
        )
        self.assertEqual((response.tasks, response.observations, response.tool_calls), ([], [], []))
        (seen,) = self.fake.seen
        body = json.loads(seen.body)
        self.assertEqual(body["messages"][0]["role"], "system")
        # OpenAI's provider reads no key of one request, as RoomKit's own
        # does not: the configuration's is sent, and nothing of the other.
        self.assertEqual(seen.headers["authorization"], f"Bearer {KEY}")
        self.assertNotIn("placeholder-of-one-request", seen.body.decode())

    async def test_a_switch_of_the_configuration_reaches_the_wire(self) -> None:
        self.fake.answer(Whole(200, JSON, completion("Yes.")), Whole(200, JSON, completion("Yes.")))
        await self.provider().generate(HELLO)
        await self.provider(use_max_completion_tokens=True).generate(HELLO)
        left, stated = (set(json.loads(seen.body)) for seen in self.fake.seen)
        cap = {"max_tokens", "max_completion_tokens"}
        self.assertEqual((left & cap, stated & cap), ({"max_tokens"}, {"max_completion_tokens"}))

    async def test_a_stream_gives_roomkit_s_events(self) -> None:
        self.fake.answer(
            Reads(200, EVENT_STREAM, reasoning_then_text()),
            Reads(200, EVENT_STREAM, call_events("lookup_order", '{"number": "A-1"}')),
            Reads(200, EVENT_STREAM, events("Hel", "lo.")),
        )
        provider = self.provider()
        said = [event async for event in provider.generate_structured_stream(HELLO)]
        kinds = [StreamThinkingDelta, StreamTextDelta, StreamDone]
        self.assertEqual([type(event) for event in said], kinds)
        self.assertEqual((said[0].thinking, said[1].text), ("They greet me.", "Hello."))
        called = [event async for event in provider.generate_structured_stream(HELLO)]
        kinds = [StreamToolCallDelta, StreamToolCall, StreamDone]
        self.assertEqual([type(event) for event in called], kinds)
        self.assertEqual(called[1].arguments, {"number": "A-1"})
        self.assertFalse(called[1].partial)
        self.assertEqual([piece async for piece in provider.generate_stream(HELLO)], ["Hel", "lo."])

    async def test_the_models_an_endpoint_lists_are_roomkit_s(self) -> None:
        listed = {"object": "list", "data": [{"id": "gpt-4o"}, {"id": "local-model"}]}
        self.fake.answer(Whole(200, JSON, json.dumps(listed).encode()))
        models = await self.provider().list_models()
        self.assertTrue(all(isinstance(model, ModelInfo) for model in models))
        self.assertEqual([model.id for model in models], ["gpt-4o", "local-model"])
        self.assertEqual(models[0].display_name, "GPT-4o")

    async def test_a_failure_is_roomkit_s_provider_error_with_its_attributes(self) -> None:
        refusal = {"error": {"message": "Rate limit reached.", "type": "rate_limit_error"}}
        self.fake.answer(
            Whole(429, JSON, json.dumps(refusal).encode()),
            Whole(429, JSON, json.dumps(refusal).encode()),
        )
        provider = self.provider()
        with self.assertRaises(ProviderError) as whole:
            await provider.generate(HELLO)
        with self.assertRaises(ProviderError) as streamed:
            await anext(provider.generate_structured_stream(HELLO))
        said = "the provider answered HTTP 429 (rate_limit_error): Rate limit reached."
        for failed in (whole.exception, streamed.exception):
            self.assertIs(type(failed), ProviderError)
            self.assertEqual(failed.args, (said,))
            self.assertEqual(str(failed), f"openai (429): {said}")
            self.assertEqual(
                (failed.retryable, failed.provider, failed.status_code, failed.before_request),
                (True, "openai", 429, False),
            )
            self.assertIsNone(failed.context_overflow)

    async def test_a_response_schema_s_failure_is_roomkit_s_with_its_reason(self) -> None:
        schema = {
            "type": "object",
            "properties": {"label": {"type": "string"}},
            "required": ["label"],
            "additionalProperties": False,
        }
        context = HELLO.model_copy(update={"response_schema": schema})
        with self.assertRaises(ResponseSchemaError) as refused:
            await self.provider(supports_response_schema=False).generate(context)
        error = refused.exception
        self.assertEqual(
            (error.reason, error.before_request, error.retryable), ("unsupported", True, False)
        )
        self.assertEqual(self.fake.seen, [])

    async def test_a_context_the_contract_refuses_fails_before_the_request(self) -> None:
        # RoomKit takes any role and its own provider sends it; the contract
        # knows four.
        context = AIContext(messages=[AIMessage(role="developer", content="Be brief.")])
        provider = self.provider()
        with self.assertRaises(ProviderError) as whole:
            await provider.generate(context)
        with self.assertRaises(ProviderError) as streamed:
            await anext(provider.generate_structured_stream(context))
        for refused in (whole.exception, streamed.exception):
            self.assertTrue(refused.before_request)
            self.assertFalse(refused.retryable)
            # The provider's own label, as on any of its failures.
            self.assertEqual(refused.provider, "openai")
            self.assertTrue(str(refused).startswith("openai: the request is refused: "))
        self.assertEqual(self.fake.seen, [])

    async def test_neither_key_is_in_the_json_that_crosses(self) -> None:
        config = OpenAIConfig(**local_config(self.fake.port))
        self.assertNotIn(KEY, config.model_dump_json())
        context = AIContext(
            messages=HELLO.messages, metadata={"api_key": "placeholder-of-one-request"}
        )
        self.assertNotIn("placeholder-of-one-request", OpenAI(config)._request(context))

    async def test_the_time_a_connection_may_take_reaches_the_client(self) -> None:
        # A socket that listens and accepts nothing, its queue full: a
        # connection to it never opens. With an answer's time out of reach,
        # the connection's is what ends the call.
        with socket.socket() as full:
            full.bind(("127.0.0.1", 0))
            full.listen(0)
            waiting = [socket.socket() for _ in range(3)]
            for held in waiting:
                held.setblocking(False)
                held.connect_ex(full.getsockname())
            settings = local_config(full.getsockname()[1])
            provider = OpenAI(OpenAIConfig(**{**settings, "connect_timeout": 0.05}))
            with self.assertRaises(ProviderError) as failed:
                await provider.generate(HELLO)
            self.assertTrue(failed.exception.retryable)
            self.assertIsNone(failed.exception.status_code)
            for held in waiting:
                held.close()

    async def test_the_first_token_of_a_whole_answer_is_recorded_once(self) -> None:
        self.fake.answer(Whole(200, JSON, completion("Yes.")), Whole(401, JSON, b"{}"))
        provider = self.provider()
        asked = time.monotonic()
        await provider.generate(HELLO)
        (metric,) = self.first_tokens()
        self.assertEqual(metric["unit"], "ms")
        # Its value: the milliseconds the answer took to come.
        self.assertIsInstance(metric["value"], float)
        self.assertTrue(0 < metric["value"] <= (time.monotonic() - asked) * 1000, metric)
        self.assertEqual(
            metric["attributes"], {"provider": "OpenAIAIProvider", "model": "local-model"}
        )
        # A request that failed recorded none.
        with self.assertRaises(ProviderError):
            await provider.generate(HELLO)
        self.assertEqual(len(self.first_tokens()), 1)

    async def test_a_whole_answer_of_calls_alone_records_no_first_token(self) -> None:
        function = {"name": "lookup_order", "arguments": '{"number": "A-1"}'}
        message = {
            "role": "assistant",
            "content": None,
            "tool_calls": [{"id": "call_1", "type": "function", "function": function}],
        }
        body = json.loads(completion(""))
        body["choices"] = [{"index": 0, "message": message, "finish_reason": "tool_calls"}]
        self.fake.answer(Whole(200, JSON, json.dumps(body).encode()))
        called = await self.provider().generate(HELLO)
        self.assertEqual([call.name for call in called.tool_calls], ["lookup_order"])
        self.assertEqual(self.first_tokens(), [])

    async def test_the_first_token_of_a_stream_is_its_first_text_or_reasoning(self) -> None:
        cases = [
            ("text", events("Hel", "lo.", "!"), 1),
            ("reasoning then text", reasoning_then_text(), 1),
            ("a call alone", call_events("lookup_order", '{"number": "A-1"}'), 0),
        ]
        for label, reads, recorded in cases:
            with self.subTest(stream=label):
                self.telemetry.metrics.clear()
                self.fake.answer(Reads(200, EVENT_STREAM, reads))
                seen: list[int] = []
                async for _ in self.provider().generate_structured_stream(HELLO):
                    seen.append(len(self.first_tokens()))
                self.assertEqual(len(self.first_tokens()), recorded)
                if recorded:
                    # It was recorded when the first event came, not at the end.
                    self.assertEqual(seen[0], 1)
        self.telemetry.metrics.clear()
        self.fake.answer(Reads(200, EVENT_STREAM, events("Hel", "lo.")))
        async for _ in self.provider().generate_stream(HELLO):
            pass
        self.assertEqual(len(self.first_tokens()), 1)

    async def test_a_provider_no_channel_handed_telemetry_records_nothing(self) -> None:
        self.fake.answer(Whole(200, JSON, completion("Yes.")))
        provider = OpenAI(OpenAIConfig(**local_config(self.fake.port)))
        self.assertEqual((await provider.generate(HELLO)).content, "Yes.")
        self.assertEqual(self.first_tokens(), [])

    async def test_the_responses_api_is_asked_where_the_configuration_says_so(self) -> None:
        self.fake.answer(
            Reads(200, EVENT_STREAM, response_events("Hel", "lo.")),
            Reads(200, EVENT_STREAM, response_events("Hel", "lo.")),
        )
        provider = self.provider(api="responses", tool_namespace=NAMESPACE)
        context = AIContext(messages=HELLO.messages, tools=[ORDER])
        response = await provider.generate(context)
        self.assertEqual((response.content, response.finish_reason), ("Hello.", "stop"))
        said = [event async for event in provider.generate_structured_stream(context)]
        texts = [event.text for event in said if isinstance(event, StreamTextDelta)]
        self.assertEqual(texts, ["Hel", "lo."])
        self.assertIsInstance(said[-1], StreamDone)
        self.assertEqual(len(self.fake.seen), 2)
        for seen in self.fake.seen:
            self.assertEqual((seen.method, seen.target), ("POST", "/v1/responses"))
            self.assertEqual(seen.headers["authorization"], f"Bearer {KEY}")
            body = json.loads(seen.body)
            self.assertEqual((body["stream"], body["store"]), (True, False))
            # The tools, declared under the namespace.
            (declared,) = body["tools"]
            name, description = NAMESPACE
            self.assertEqual(
                (declared["type"], declared["name"], declared["description"]),
                ("namespace", name, description),
            )
            self.assertEqual([tool["name"] for tool in declared["tools"]], [ORDER.name])

    async def test_chat_completions_is_asked_where_the_configuration_says_nothing(self) -> None:
        self.fake.answer(Whole(200, JSON, completion("Yes.")))
        await self.provider(api="chat_completions").generate(HELLO)
        (seen,) = self.fake.seen
        self.assertEqual(seen.target, "/v1/chat/completions")

    async def test_a_source_is_asked_before_each_try_of_each_request(self) -> None:
        asked: list[int] = []

        async def source() -> str:
            asked.append(len(asked))
            return f"placeholder-token-{len(asked) - 1}"

        listed = {"object": "list", "data": [{"id": "local-model"}]}
        self.fake.answer(
            Whole(503, {**JSON, "retry-after-ms": "1"}, b"{}"),
            Whole(200, JSON, completion("Yes.")),
            Reads(200, EVENT_STREAM, events("Yes.")),
            Reads(200, EVENT_STREAM, response_events("Yes.")),
            Whole(200, JSON, json.dumps(listed).encode()),
        )
        provider = self.provider(api_key=None, token_source=source, max_retries=1)
        self.assertEqual((await provider.generate(HELLO)).content, "Yes.")
        self.assertEqual(len(asked), 2)
        streamed = [event async for event in provider.generate_structured_stream(HELLO)]
        self.assertIsInstance(streamed[-1], StreamDone)
        responses = self.provider(api="responses", token_source=source)
        self.assertEqual((await responses.generate(HELLO)).content, "Yes.")
        await provider.list_models()
        sent = [seen.headers["authorization"] for seen in self.fake.seen]
        self.assertEqual(sent, [f"Bearer placeholder-token-{n}" for n in range(5)])
        self.assertEqual(len(asked), 5)

    async def test_a_configured_authorization_replaces_the_source_which_is_not_asked(self) -> None:
        asked: list[int] = []

        async def source() -> str:
            asked.append(1)
            return "placeholder-token-unused"

        self.fake.answer(Whole(200, JSON, completion("Yes.")))
        headers = {"Authorization": "Custom host-made"}
        await self.provider(token_source=source, default_headers=headers).generate(HELLO)
        (seen,) = self.fake.seen
        self.assertEqual(seen.headers["authorization"], "Custom host-made")
        self.assertEqual(asked, [])

    async def test_a_source_that_gives_no_token_fails_before_anything_is_sent(self) -> None:
        refused = ProviderError("sign in again", retryable=True, provider="host")
        broken = RuntimeError("placeholder-token-in-a-failure")

        def raising(error: BaseException) -> object:
            async def source() -> str:
                raise error

            return source

        def returning(value: object) -> object:
            async def source() -> object:
                return value

            return source

        # Each source, and what the failure says: a ProviderError's words,
        # else RoomKit's.
        sources = [
            (raising(refused), "sign in again", refused),
            (raising(broken), "the token source gave no token", broken),
            (returning(""), "the token source gave no token", None),
            (returning(None), "the token source gave no token", None),
            (returning(42), "the token source gave no token", None),
            (returning(b"placeholder-token-bytes"), "the token source gave no token", None),
        ]
        for source, words, cause in sources:
            for api in ("chat_completions", "responses"):
                provider = self.provider(token_source=source, api=api, max_retries=2)
                with self.subTest(words=words, cause=cause, api=api):
                    with self.assertRaises(ProviderError) as whole:
                        await provider.generate(HELLO)
                    with self.assertRaises(ProviderError) as streamed:
                        await anext(provider.generate_structured_stream(HELLO))
                    with self.assertRaises(ProviderError) as listing:
                        await provider.list_models()
                    for failed in (whole.exception, streamed.exception, listing.exception):
                        self.assertIs(type(failed), ProviderError)
                        self.assertEqual(failed.args, (words,))
                        self.assertEqual(
                            (
                                failed.retryable,
                                failed.provider,
                                failed.status_code,
                                failed.context_overflow,
                                failed.before_request,
                            ),
                            (False, "openai", None, False, True),
                        )
                        if cause is not None:
                            self.assertIs(failed.__cause__, cause)
                        self.assertNotIn(KEY, str(failed))
                        self.assertNotIn("placeholder-token", str(failed))
        # Nothing was sent, and the key never in a token's place.
        self.assertEqual(self.fake.seen, [])

    async def test_a_source_s_token_is_in_no_failure(self) -> None:
        token = "placeholder-token-echoed-back"

        async def source() -> str:
            return token

        refusal = {"error": {"message": f"credential {token} refused", "type": "invalid_api_key"}}
        self.fake.answer(Whole(401, JSON, json.dumps(refusal).encode()))
        with self.assertRaises(ProviderError) as failed:
            await self.provider(token_source=source).generate(HELLO)
        self.assertEqual(failed.exception.status_code, 401)
        self.assertNotIn(token, str(failed.exception))
        self.assertNotIn(token, repr(failed.exception.args))

    async def test_a_source_is_asked_on_the_loop_of_the_call(self) -> None:
        loops: list[asyncio.AbstractEventLoop] = []

        async def source() -> str:
            loops.append(asyncio.get_running_loop())
            return "placeholder-token-of-the-loop"

        self.fake.answer(Whole(200, JSON, completion("Yes.")))
        await self.provider(token_source=source).generate(HELLO)
        self.assertEqual(loops, [asyncio.get_running_loop()])

    async def test_cancelling_a_call_or_closing_a_stream_closes_its_connection(self) -> None:
        self.fake.answer(Silent(), Reads(200, EVENT_STREAM, events("Hel")[:1], then="silent"))
        provider = self.provider()
        asking = asyncio.create_task(provider.generate(HELLO))
        await self.fake.received()
        asking.cancel()
        await self.fake.closed()
        with self.assertRaises(asyncio.CancelledError):
            await asking
        stream = provider.generate_structured_stream(HELLO)
        self.assertEqual((await anext(stream)).text, "Hel")
        await stream.aclose()
        await self.fake.closed()
        self.assertIsNone(await provider.close())


if __name__ == "__main__":
    unittest.main()
