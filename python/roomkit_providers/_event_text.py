"""The text a transport sends of an event, as RoomKit's transports read it.

A copy of RoomKit's ``roomkit.providers.utils.extract_event_text``, its
code word for word, which no ``__all__`` of RoomKit lists: a module path of
RoomKit is its own and may move, so the package keeps the rule here and its
tests hold the copy to RoomKit's. RoomKit's public
``roomkit.memory.extract_event_text`` is another rule, the memory layer's.
"""

from __future__ import annotations

from roomkit.models import RoomEvent


def extract_event_text(event: RoomEvent) -> str:
    """The text a transport can send for ``event``: the content's body, or ``""``.

    ``TextContent``, ``RichContent``, ``SystemContent`` and ``TemplateContent``
    carry a body; media, location and tool-call content carry none and yield
    the empty string, which the transports answer with ``empty_message``. A
    template with no body yields the empty string too, never ``"None"``.
    """
    body = getattr(event.content, "body", None)
    return body if isinstance(body, str) else ""
