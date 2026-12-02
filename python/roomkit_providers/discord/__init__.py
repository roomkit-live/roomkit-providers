"""The Discord providers, one module per vendor.

Each vendor's module holds a RoomKit source of Discord's gateway, which
takes the place of RoomKit's ``DiscordGatewaySource``, and a RoomKit
``DiscordProvider`` built over it, which takes the place of RoomKit's
``DiscordBotProvider``: given to RoomKit's ``DiscordChannel`` as RoomKit's
own is. It holds their configuration, under the vendor's own name, and the
readers of a message, as RoomKit's functions of the same names read one.

What every Discord provider here shares is written once, in this package:
the gateway's events cross from the native module as a stream, each
message emitted as RoomKit's ``InboundMessage`` and each reaction handed to
``on_event`` as RoomKit's source hands it; a send crosses to the contract
the Rust providers implement, and what they answer comes back as RoomKit's
``ProviderResult``, the time the send's request took written on the
telemetry the channel hands the provider. A host's own parser is handed a
``DiscordMessage``: the attributes of discord.py's message RoomKit's
parser reads.
"""

from __future__ import annotations

from ._provider import (
    DiscordMessage,
    MessageAttachment,
    MessageAuthor,
    MessageChannel,
    MessageGuild,
    MessageReference,
)

__all__ = [
    "DiscordMessage",
    "MessageAttachment",
    "MessageAuthor",
    "MessageChannel",
    "MessageGuild",
    "MessageReference",
]
