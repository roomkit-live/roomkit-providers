"""Voice dashboard lifecycle. Rich is optional until a dashboard is opened."""

from __future__ import annotations

import asyncio
import logging
import sys
from typing import TYPE_CHECKING

from roomkit_providers.voice._support import cancel_and_wait

from ._hooks import register_console_hooks, unregister_console_hooks
from ._state import ConsoleState, LogRingBuffer

if TYPE_CHECKING:
    from rich.live import Live
    from roomkit import RoomKit


class RoomKitConsole:
    """Full-screen terminal dashboard for RoomKit voice agent development.

    Provides a rich dashboard with panels for voice status, audio meters,
    conversation history, debug logs, and stats. Enable with a single line::

        console = RoomKitConsole(kit)

    Requires the ``rich`` library::

        pip install roomkit-providers[console]
    """

    def __init__(
        self,
        kit: RoomKit,
        *,
        log_level: int = logging.DEBUG,
        refresh_rate: float = 4.0,
    ) -> None:
        try:
            from rich.console import Console as RichConsole
        except ImportError as exc:
            raise ImportError(
                "RoomKitConsole needs Rich. Install roomkit-providers[console]."
            ) from exc

        if refresh_rate <= 0:
            raise ValueError("refresh_rate must be positive")
        self._kit = kit
        self._state = ConsoleState()
        self._refresh_rate = refresh_rate
        self._hook_names: list[str] = []
        self._original_handlers: list[logging.Handler] = []
        self._log_buffer = LogRingBuffer(max_records=200)
        self._live: Live | None = None
        self._refresh_task: asyncio.Task[None] | None = None
        self._is_tty = hasattr(sys.stdout, "isatty") and sys.stdout.isatty()
        self._console = RichConsole(stderr=True)
        self._original_level: int = logging.WARNING

        if self._is_tty:
            # Fail before taking over the terminal or installing hooks.
            asyncio.get_running_loop()
        self._hook_names = register_console_hooks(kit, self._state)
        self._setup_logging(log_level)

        if self._is_tty:
            try:
                self._start_live()
            except BaseException:
                self._restore()
                raise

    @property
    def state(self) -> ConsoleState:
        """The current console state (read-only access for inspection)."""
        return self._state

    def _setup_logging(self, level: int) -> None:
        """Install the log ring buffer handler."""
        root = logging.getLogger()
        self._original_handlers = list(root.handlers)
        self._original_level = root.level

        for h in self._original_handlers:
            root.removeHandler(h)

        self._log_buffer.setLevel(level)
        root.addHandler(self._log_buffer)
        if root.level > level:
            root.setLevel(level)

    def _start_live(self) -> None:
        """Start the Rich Live full-screen dashboard."""
        from rich.live import Live

        from ._panels import _build_dashboard

        self._live = Live(
            _build_dashboard(
                self._state,
                self._log_buffer,
                self._console.height,
                self._console.width,
            ),
            console=self._console,
            refresh_per_second=self._refresh_rate,
            screen=True,
            auto_refresh=False,
        )
        self._live.start()
        self._refresh_task = asyncio.create_task(
            self._refresh_loop(), name="roomkit-console-refresh"
        )

    async def _refresh_loop(self) -> None:
        """Periodically update the dashboard with current state."""
        from ._panels import _build_dashboard

        try:
            while True:
                if self._live is not None:
                    self._live.update(
                        _build_dashboard(
                            self._state,
                            self._log_buffer,
                            self._console.height,
                            self._console.width,
                        ),
                        refresh=True,
                    )
                await asyncio.sleep(1.0 / self._refresh_rate)
        except asyncio.CancelledError:
            pass

    async def stop(self) -> None:
        """Stop the dashboard and restore original logging."""
        try:
            await cancel_and_wait(self._refresh_task)
        finally:
            self._refresh_task = None
            self._restore()

    def _restore(self) -> None:
        if not self._hook_names:
            return
        try:
            if self._live is not None:
                self._live.stop()
        finally:
            self._live = None
            root = logging.getLogger()
            root.removeHandler(self._log_buffer)
            for handler in self._original_handlers:
                root.addHandler(handler)
            root.setLevel(self._original_level)
            self._original_handlers.clear()
            unregister_console_hooks(self._kit, self._hook_names)
            self._hook_names.clear()
