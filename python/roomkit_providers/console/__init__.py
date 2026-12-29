"""Optional terminal interfaces for the RoomKit Python SDK.

Install ``roomkit-providers[console]`` for the voice dashboard and interactive
shell. RoomKit owns the CLI channel and the discussion controller.
"""

from ._display import RoomKitConsole
from ._terminal import Choice, terminal_input, terminal_select

__all__ = ["Choice", "RoomKitConsole", "terminal_input", "terminal_select"]
