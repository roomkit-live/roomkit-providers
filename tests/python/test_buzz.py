"""The package's Buzz relay source, provider and configuration, as RoomKit's
own: the same names, parameters and defaults, RoomKit's configuration
accepted, no text showing the key; and RoomKit's ``BuzzAgent`` running a
``BuzzRelay`` as it runs RoomKit's ``BuzzRelaySource``, against a local
fake of a relay."""

from __future__ import annotations

import asyncio
import copy
import inspect
import unittest
from collections.abc import Callable
from typing import Any

from buzz_relay import RelayFake
from buzz_replay import Around, Handed, SharedAuthority, built, environment, fixture
from pydantic import ValidationError
from roomkit import RoomKit
from roomkit.channels import BuzzChannel
from roomkit.providers.buzz import BuzzAgent, BuzzAgentStopCause, BuzzProvider
from roomkit.providers.buzz import BuzzConfig as RoomKitBuzzConfig
from roomkit.sources import buzz as roomkit_buzz
from roomkit.sources.base import SourceStatus
from roomkit_providers.buzz import relay
from roomkit_providers.buzz.relay import Buzz, BuzzConfig, BuzzRelay

# The agent's key of the capture: a fixed test key, no one's.
KEY = "704a811c0ff7b229a1eff7c93f1ee8bc56df68bef79381b079d24f45b582d0f7"
CHANNEL = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d"
OWNER = "203787343cd914801198735d33957999371b2c27b4d27c59dc78619f1ebf065d"
RELAY_URL = "wss://relay.example:7443"
# How long a test waits for what it expects before it fails.
DEADLINE = 10.0


def parameters(function: Callable[..., Any]) -> list[tuple[str, Any, Any]]:
    """Each parameter of `function`: its name, kind and default, its
    annotation left out (the package's are its own types)."""
    signature = inspect.signature(function)
    return [(p.name, p.kind, p.default) for p in signature.parameters.values()]


def relay_of(config: Any = None, **arguments: Any) -> BuzzRelay:
    config = config or BuzzConfig(relay_url=RELAY_URL, private_key=KEY)
    return BuzzRelay(config, relay_channel_id=CHANNEL, **arguments)


class PublicApiTests(unittest.TestCase):
    # Each name takes RoomKit's parameters, in RoomKit's order, with
    # RoomKit's defaults.
    def test_the_signatures_are_roomkit_s(self) -> None:
        pairs = [
            (BuzzRelay.__init__, roomkit_buzz.BuzzRelaySource.__init__),
            (Buzz.__init__, BuzzProvider.__init__),
            (Buzz.send, BuzzProvider.send),
            (Buzz.send_reaction, BuzzProvider.send_reaction),
            (Buzz.remove_reaction, BuzzProvider.remove_reaction),
            (Buzz.close, BuzzProvider.close),
            (BuzzRelay.start, roomkit_buzz.BuzzRelaySource.start),
            (BuzzRelay.stop, roomkit_buzz.BuzzRelaySource.stop),
            (BuzzRelay._watch_end, roomkit_buzz.BuzzRelaySource._watch_end),
            (BuzzConfig.from_env, RoomKitBuzzConfig.from_env),
            (relay.parse_buzz_event, roomkit_buzz.parse_buzz_event),
            (relay.parse_buzz_reaction, roomkit_buzz.parse_buzz_reaction),
            (relay.default_message_parser, roomkit_buzz.default_message_parser),
        ]
        for ours, roomkit in pairs:
            with self.subTest(name=roomkit.__qualname__):
                self.assertEqual(parameters(ours), parameters(roomkit))

    def test_the_configuration_has_roomkit_s_fields_and_defaults(self) -> None:
        def fields(config: Any) -> list[tuple[str, Any, bool]]:
            return [
                (name, field.default, field.is_required())
                for name, field in config.model_fields.items()
            ]

        self.assertEqual(fields(BuzzConfig), fields(RoomKitBuzzConfig))

    def test_the_source_s_members_are_roomkit_s(self) -> None:
        source = relay_of()
        self.assertEqual(source.channel_id, "buzz")
        self.assertEqual(source.name, "buzz:buzz")
        self.assertEqual(source.status, SourceStatus.STOPPED)
        self.assertIsNone(source.on_owner_command)

        async def command(name: str, event: dict[str, Any]) -> None:
            return None

        source.on_owner_command = command
        self.assertIs(source.on_owner_command, command)
        self.assertEqual(Buzz(source).name, "buzz")


class ConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration builds the same source and provider, for
    # a host that moves from RoomKit's source.
    async def test_roomkit_s_configuration_builds_the_source(self) -> None:
        config = RoomKitBuzzConfig(relay_url=RELAY_URL, private_key=KEY)
        source = BuzzRelay(config, "buzz-main", relay_channel_id=CHANNEL)
        self.assertEqual(source.name, "buzz:buzz-main")
        provider = Buzz(source)
        self.assertEqual(provider.name, "buzz")
        await provider.close()

    def test_another_provider_s_configuration_is_refused(self) -> None:
        with self.assertRaises(TypeError):
            BuzzRelay(object(), relay_channel_id=CHANNEL)  # type: ignore[arg-type]
        with self.assertRaises(TypeError):
            Buzz(object())  # type: ignore[arg-type]

    # The owner is read as RoomKit reads it, and refused where RoomKit
    # refuses it.
    def test_the_owner_is_read_as_roomkit_reads_it(self) -> None:
        written = f"  {OWNER.upper()} "
        for config in (BuzzConfig, RoomKitBuzzConfig):
            with self.subTest(config=config.__module__):
                read = config(relay_url=RELAY_URL, private_key=KEY, owner_pubkey=written)
                self.assertEqual(read.owner_pubkey, OWNER)
                with self.assertRaises(ValidationError):
                    config(relay_url=RELAY_URL, private_key=KEY, owner_pubkey="not a key")

    # from_env reads Buzz's identity variables as RoomKit's, and refuses
    # an identityless agent in RoomKit's words.
    def test_from_env_is_roomkit_s(self) -> None:
        variables = {
            "BUZZ_PRIVATE_KEY": KEY,
            "BUZZ_RELAY_URL": RELAY_URL,
            "BUZZ_AUTH_TAG": "",
            "NOSTR_PRIVATE_KEY": "",
        }
        with environment(**variables):
            ours = BuzzConfig.from_env(leave_on_stop=True)
            theirs = RoomKitBuzzConfig.from_env(leave_on_stop=True)
        held = ours.model_dump(exclude={"private_key"})
        self.assertEqual(held, theirs.model_dump(exclude={"private_key"}))
        self.assertEqual(ours.private_key.get_secret_value(), KEY)
        for unset in ("BUZZ_PRIVATE_KEY", "BUZZ_RELAY_URL"):
            remaining = {name: value for name, value in variables.items() if name != unset}
            with self.subTest(unset=unset), environment(**remaining):
                said = []
                for config in (BuzzConfig, RoomKitBuzzConfig):
                    with self.assertRaises(ValueError) as raised:
                        config.from_env()
                    said.append(str(raised.exception))
                self.assertEqual(said[0], said[1])

    # No repr, no str shows the key.
    def test_no_text_shows_the_key(self) -> None:
        config = BuzzConfig(relay_url=RELAY_URL, private_key=KEY)
        source = relay_of(config)
        provider = Buzz(source)
        for shown in (config, source, provider, source._native, provider._native):
            self.assertNotIn(KEY, repr(shown))
            self.assertNotIn(KEY, str(shown))


class ReaderTests(unittest.TestCase):
    # The parser default_message_parser makes reads as parse_buzz_event.
    def test_the_default_parser_reads_as_parse_buzz_event(self) -> None:
        cases = [case for case in fixture("inbound")["cases"] if case["call"] == "parse_buzz_event"]
        for case in cases:
            request = case["request"]
            if "error" in case["expected"]:
                continue
            arguments = {"ignore_own": request.get("ignore_own", True)}
            parser = relay.default_message_parser(request["channel_id"], **arguments)
            with self.subTest(case=case["name"]):
                self.assertEqual(
                    parser(request["event"], request.get("own_pubkey")),
                    relay.parse_buzz_event(
                        request["event"],
                        request["channel_id"],
                        own_pubkey=request.get("own_pubkey"),
                        **arguments,
                    ),
                )


class BuzzAgentTests(unittest.IsolatedAsyncioTestCase):
    """RoomKit's ``BuzzAgent`` runs the package's source in place of
    RoomKit's: it takes the owner's commands over, hears the source end by
    itself, and stops it through the kit, the agent's goodbye said on the
    wire."""

    async def asyncSetUp(self) -> None:
        self.authority = SharedAuthority()
        self.addCleanup(self.authority.close)

    async def run_agent(self, name: str) -> tuple[BuzzAgentStopCause, BuzzRelay, list[Any]]:
        """RoomKit's agent running a kit whose Buzz channel is the
        package's, over the source of the capture's case `name`, against a
        fake relay that serves the case: why the agent stopped, the source,
        and the frames the fake saw."""
        case = copy.deepcopy(next(c for c in fixture("inbound")["cases"] if c["name"] == name))
        presence = case["config"].get("announce_presence") is not False
        async with (
            RelayFake(case["request"]["attempts"], presence, self.authority.served) as fake,
            Around(case, fake, self.authority) as around,
        ):
            source, replay = built(case, around, Handed())
            fake.serve(replay, source._native.until_handled)
            kit = RoomKit()
            kit.register_channel(BuzzChannel("buzz", provider=Buzz(source)))
            agent = BuzzAgent(kit, [source])
            try:
                cause = await asyncio.wait_for(agent.run(), DEADLINE)
            finally:
                replay.stopped()
            connections = await asyncio.wait_for(fake.connections_written(), DEADLINE)
        return cause, source, connections[0]["frames"]

    # The relay closing with 1008 (the community deleted) ends the source
    # by itself: the agent hears it and stops, the source in error.
    async def test_a_community_deleted_ends_the_agent(self) -> None:
        with self.assertLogs(level="WARNING") as logged:
            cause, source, frames = await self.run_agent("a_policy_close_once_connected")
        said = "Buzz source buzz: the relay closed with 1008, the community is deleted"
        self.assertIn(said, "\n".join(logged.output))
        self.assertEqual(cause, BuzzAgentStopCause.SOURCE_ENDED)
        self.assertEqual(source.status, SourceStatus.ERROR)
        health = await source.healthcheck()
        self.assertEqual(health.error, "community deleted (close 1008)")
        self.assertIn({"relay closes": {"code": 1008, "reason": ""}}, frames)

    # The owner's !shutdown goes to the agent, which takes the source's
    # commands over: it stops, and its kit's close stops the source, which
    # says it is offline and closes the connection.
    async def test_the_owner_s_shutdown_stops_the_agent(self) -> None:
        with self.assertLogs("roomkit.providers.buzz.agent", "INFO") as logged:
            cause, source, frames = await self.run_agent(
                "a_shutdown_from_the_owner_named_by_owner_pubkey"
            )
        self.assertEqual(cause, BuzzAgentStopCause.OWNER_SHUTDOWN)
        self.assertIn("owner_shutdown", "\n".join(logged.output))
        self.assertEqual(source.status, SourceStatus.STOPPED)
        said = [frame["client"] for frame in frames if "client" in frame]
        presences = [sent[1]["content"] for sent in said if sent[:1] == ["EVENT"]]
        self.assertEqual(presences[-1], "offline")
        self.assertEqual(frames[-1], {"client closes": {"code": 1000, "reason": ""}})


if __name__ == "__main__":
    unittest.main()
