"""The RCS providers (RFC Appendix A.7), one module per vendor.

Each is a RoomKit ``RCSProvider``: it is given to RoomKit's ``RCSChannel``
as RoomKit's own is. A vendor's module holds its class and its
configuration, under the vendor's own name, and the reader of its webhook,
as RoomKit's function of the same name reads one.

What every RCS provider here shares is written once, in this package: a
send crosses to the contract the Rust providers implement, and what they
answer comes back as RoomKit's ``RCSDeliveryResult``, the time the send's
request took written on the telemetry the channel hands the provider.
"""

from __future__ import annotations

__all__: list[str] = []
