"""Exercise the installed terminal adapters without requiring a real terminal."""

import asyncio
import io
import logging
import sys
import unittest
from unittest.mock import AsyncMock, Mock, patch

from prompt_toolkit.input import create_pipe_input
from prompt_toolkit.output import DummyOutput
from roomkit import RoomKit
from roomkit.models import InboundMessage, TextContent
from roomkit_providers.console import RoomKitConsole, terminal_input, terminal_select
from roomkit_providers.console._chat import ConsoleBannerData
from roomkit_providers.console._shell import QueuedCommand, active_shell_app, run_shell


class ConsoleTests(unittest.IsolatedAsyncioTestCase):
    async def test_plain_prompts_without_terminal_extras(self):
        with (
            patch.dict(sys.modules, {"rich.console": None}),
            patch("roomkit_providers.console._terminal._active_app", return_value=None),
            patch("builtins.input", side_effect=["hello", "2", EOFError]),
            patch("sys.stdout", new=io.StringIO()),
        ):
            self.assertEqual(await terminal_input(), "hello")
            self.assertEqual(await terminal_select([("a", "Alpha"), ("b", "Beta")]), "b")
            self.assertIsNone(await terminal_select(["Cancel"]))
            with self.assertRaisesRegex(ImportError, r"roomkit-providers\[console\]"):
                RoomKitConsole(Mock())

    async def test_dashboard_restores_logging_and_unregisters_hooks(self):
        root = logging.getLogger()
        before = root.handlers[:], root.level
        kit = RoomKit()
        self.addAsyncCleanup(kit.close)
        with patch("roomkit_providers.console._display.sys") as system:
            system.stdout.isatty.return_value = False
            console = RoomKitConsole(kit)
            try:
                self.assertEqual(console.state.voice_state, "idle")
                self.assertNotEqual(root.handlers, before[0])
            finally:
                await console.stop()
            self.assertEqual((root.handlers, root.level), before)

    async def test_failed_display_restores_logging_and_hooks(self):
        kit = Mock()
        root = logging.getLogger()
        before = root.handlers[:], root.level
        with (
            patch("roomkit_providers.console._display.sys") as system,
            patch("rich.live.Live.start", side_effect=OSError("terminal disconnected")),
            patch("rich.live.Live.stop"),
        ):
            system.stdout.isatty.return_value = True
            with self.assertRaisesRegex(OSError, "disconnected"):
                RoomKitConsole(kit)
        self.assertEqual((root.handlers, root.level), before)
        hooks = kit.hooks_for.return_value
        self.assertGreater(hooks.register.call_count, 0)
        self.assertEqual(hooks.register.call_count, hooks.remove_global_hook.call_count)

    async def test_failed_command_keeps_arguments_private_and_next_line_goes_to_its_room(self):
        kit = AsyncMock()
        delivered = asyncio.Event()
        kit.process_inbound.side_effect = lambda *args, **kwargs: delivered.set()
        message = InboundMessage(
            channel_id="cli", sender_id="user", content=TextContent(body="hello")
        )

        async def fail(value):
            raise ValueError(value)

        def prepare(line):
            if line.startswith("/token "):
                return QueuedCommand(fail, line.split()[1])
            return message

        with (
            create_pipe_input() as pipe,
            patch("roomkit_providers.console._shell.print_user_line"),
            self.assertLogs("roomkit.console.shell", "ERROR") as logs,
        ):
            task = asyncio.create_task(
                run_shell(
                    kit,
                    "chosen",
                    prompt="> ",
                    use_color=False,
                    banner=ConsoleBannerData(version="test", room_id="chosen"),
                    prepare=prepare,
                    mounted=Mock(),
                    input=pipe,
                    output=DummyOutput(),
                )
            )
            try:
                pipe.send_text("/token private-value\nhello\n")
                await asyncio.wait_for(delivered.wait(), timeout=5)
            finally:
                pipe.send_text("quit\n")
                await asyncio.wait_for(task, timeout=5)
        self.assertIn("ValueError", logs.output[0])
        self.assertNotIn("private-value", str(logs.output))
        kit.process_inbound.assert_awaited_once_with(message, room_id="chosen")
        self.assertIsNone(active_shell_app())
