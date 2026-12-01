"""The Microsoft Teams providers (RFC Appendix A.6), one module per vendor.

Each is a RoomKit ``TeamsProvider``: it is given to RoomKit's
``TeamsChannel`` as RoomKit's own is. A vendor's module holds its class and
its configuration, under the vendor's own name, and the readers of an
activity, as RoomKit's functions of the same names read one.
"""

from __future__ import annotations

__all__: list[str] = []
