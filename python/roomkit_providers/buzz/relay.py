"""Buzz's relay: its source and its provider.

    from roomkit import RoomKit
    from roomkit.channels import BuzzChannel
    from roomkit_providers.buzz.relay import Buzz, BuzzConfig, BuzzRelay

    relay = BuzzRelay(BuzzConfig.from_env(), relay_channel_id=...)
    kit.register_channel(BuzzChannel("buzz", provider=Buzz(relay)))
    await kit.attach_source("buzz", relay)

``BuzzRelay`` is a RoomKit source: it takes the place of RoomKit's
``BuzzRelaySource``, with the same arguments, and ``roomkit_providers.buzz.agent.BuzzAgent``
runs it as it runs RoomKit's. ``Buzz`` is a RoomKit ``BuzzRelayProvider``
built over it: it takes the place of RoomKit's ``BuzzProvider``. The
readers of an event are RoomKit's functions of the same names.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr, field_validator

from ._config import Config
from ._provider import Provider, Source, event_reader, parser_reader, reaction_reader

__all__ = [
    "Buzz",
    "BuzzConfig",
    "BuzzRelay",
    "default_message_parser",
    "parse_buzz_event",
    "parse_buzz_reaction",
]


class BuzzConfig(
    Config,
    vendor="relay",
    stands_for="roomkit.providers.buzz.BuzzConfig",
    key="private_key",
):
    """What a Buzz relay source and its provider are configured with:
    RoomKit's ``BuzzConfig``.

    Attributes:
        relay_url: The relay's URL, ``wss://`` or ``https://`` (``ws://``,
            ``http://`` for a local one): its WebSocket and its HTTP bridge
            are both reached through it.
        private_key: The agent's Nostr secret key, ``nsec…`` or hex: it
            signs the agent's events and authenticates it to the relay
            (NIP-42, NIP-98).
        ignore_own: Whether the agent's own events are left out, so that
            its messages do not come back in.
        auto_join: Whether the agent joins the channel as a bot (NIP-29,
            kind 9000) on each connection.
        announce_presence: Whether the agent announces itself online
            (kind 20001) on each connection and every 30 seconds after, and
            offline when it stops.
        auth_tag: The owner's NIP-OA attestation, the JSON of an ``["auth",
            <owner>, ...]`` tag, which the agent's AUTH carries.
        leave_on_stop: Whether the agent leaves the channel (NIP-29, kind
            9022) when it stops: an agent that left a private channel
            cannot join it again by itself.
        owner_pubkey: The agent's owner, a public key in hex, for an agent
            without an attestation: the owner the attestation proves wins.
            Read in lowercase, without the blanks at its ends; anything
            else than 64 hex digits is refused.
        obey_owner_commands: Whether the owner's control commands
            (``!shutdown``, ``!cancel``, ``!rotate``, mentioning the agent)
            are obeyed. Inert while no owner is known.

    ``repr`` never shows the private key, nor the relay URL's user
    information, as RoomKit's does. ``from_env()`` builds one from Buzz's
    identity environment variables, as RoomKit's does.
    """

    relay_url: str
    private_key: SecretStr
    ignore_own: bool = True
    auto_join: bool = True
    announce_presence: bool = True
    auth_tag: str | None = None
    leave_on_stop: bool = False
    owner_pubkey: str | None = None
    obey_owner_commands: bool = True

    @field_validator("owner_pubkey")
    @classmethod
    def _owner_pubkey(cls, value: str | None) -> str | None:
        """The owner in lowercase hex, as RoomKit's configuration reads it;
        anything that is no public key refused."""
        if value is None:
            return None
        normalized = value.strip().lower()
        if len(normalized) != 64 or not set(normalized) <= set("0123456789abcdef"):
            raise ValueError("owner_pubkey must be a 64-character hex Nostr pubkey")
        return normalized


if TYPE_CHECKING:
    from roomkit.providers.buzz import BuzzConfig as RoomKitBuzzConfig

    _Accepted = BuzzConfig | RoomKitBuzzConfig
else:
    _Accepted = BuzzConfig


class BuzzRelay(Source[_Accepted], config=BuzzConfig):
    """A Buzz relay, as a RoomKit source: RoomKit's ``BuzzRelaySource``.
    Started by the kit (``attach_source``), it connects as the agent
    (NIP-42), joins the channel and announces itself where configured, and
    emits each message it reads, read as RoomKit's ``parse_buzz_event``
    reads it or by the ``parser`` it is given; it hands each reaction to
    ``on_event`` and each command of the agent's owner to
    ``on_owner_command``. It connects again whenever the connection is
    lost, until it is stopped or the relay closes for good (the community
    deleted).

    ``config`` is this module's ``BuzzConfig``, or RoomKit's own, for a
    host that moves from RoomKit's source. It is read once, when the source
    is built. No ``buzzkit`` client is held: the source has no ``client``.
    """


class Buzz(Provider[BuzzRelay], config=BuzzConfig):
    """Buzz's provider, as a RoomKit Buzz provider: RoomKit's
    ``BuzzProvider``. It posts as the agent of its source through the
    relay's HTTP bridge (NIP-98): a message, a reply in its thread, a
    reaction and its retraction; an event the relay does not accept fails
    with the relay's reason.

    ``source`` is this module's ``BuzzRelay``, whose agent it sends as.
    """


parse_buzz_event = event_reader("relay")
default_message_parser = parser_reader("relay")
parse_buzz_reaction = reaction_reader("relay")
