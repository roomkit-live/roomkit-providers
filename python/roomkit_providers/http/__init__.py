"""The HTTP webhook providers, one module per vendor.

Each is a RoomKit ``HTTPProvider``: it is given to RoomKit's ``HTTPChannel``
as RoomKit's own is. A vendor's module holds its class and its
configuration, under the vendor's own name, and the reader of its webhook,
as RoomKit's function of the same name reads one.

What every HTTP provider here shares is written once, in this package: a
send builds the body and the headers as RoomKit's provider builds them,
which a subclass may shape as it shapes RoomKit's; the native provider posts
them, and what it answers comes back as RoomKit's ``ProviderResult``, the
time the request took written on the telemetry the channel hands the
provider.
"""

from __future__ import annotations

__all__: list[str] = []
