"""The Buzz providers, one module per vendor.

Each vendor's module holds a RoomKit source of a Buzz relay, which takes
the place of RoomKit's ``BuzzRelaySource``, and a RoomKit
``BuzzRelayProvider`` built over it, which takes the place of RoomKit's
``BuzzProvider``: given to RoomKit's ``BuzzChannel`` as RoomKit's own is,
and run by the package's ``BuzzAgent`` as RoomKit's source is. It holds their
configuration, under the vendor's own name, and the readers of an event, as
RoomKit's functions of the same names read one.

What every Buzz provider here shares is written once, in this package: the
source's events cross from the native module as a stream, read one at a
time as RoomKit's source reads its relay's, each message emitted as
RoomKit's ``InboundMessage``, each reaction handed to ``on_event`` and each
owner's command to ``on_owner_command`` as RoomKit's source hands them; a
send crosses to the provider the native module holds, and what it answers
comes back as RoomKit's ``ProviderResult``.
"""

from __future__ import annotations

__all__: list[str] = []
