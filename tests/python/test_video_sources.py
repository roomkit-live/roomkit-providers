"""A screen share has one clock and one end, even across pauses or an unplugged display."""

from __future__ import annotations

import asyncio
import unittest
from itertools import chain, repeat
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

from roomkit.video import VideoFrame, VideoSessionState
from roomkit_providers.video import ScreenCaptureBackend


class ScreenTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        module = MagicMock(spec=["mss"])
        self.context = module.mss.return_value
        self.screen = self.context.__enter__.return_value
        self.screen.monitors = [{}, {"left": 0, "top": 0, "width": 4, "height": 4}]
        self.screen.grab.return_value = SimpleNamespace(rgb=bytes(48), width=4, height=4)
        with patch("roomkit_providers.video._screen._import_mss", return_value=module):
            self.backend = ScreenCaptureBackend(fps=60)
        self.addAsyncCleanup(self.backend.close)
        self.session = await self.backend.connect("room", "participant", "screen")
        self.frames: asyncio.Queue[VideoFrame] = asyncio.Queue()
        self.backend.on_video_received(lambda _, frame: self.frames.put_nowait(frame))

    async def test_resume_advances_the_same_clock(self) -> None:
        await self.backend.start_capture(self.session)
        await asyncio.wait_for(self.frames.get(), 2)
        previous = await asyncio.wait_for(self.frames.get(), 2)
        await self.backend.stop_capture(self.session)
        while not self.frames.empty():
            previous = self.frames.get_nowait()
        await self.backend.start_capture(self.session)
        current = await asyncio.wait_for(self.frames.get(), 2)
        self.assertEqual(current.sequence, previous.sequence + 1)
        self.assertGreater(current.timestamp_ms, previous.timestamp_ms)
        self.assertTrue(current.keyframe)

    async def test_monitor_loss_ends_once_and_releases_before_notifying(self) -> None:
        lost = asyncio.Event()
        events = []

        async def on_loss(session):
            events.append((session, session.state, self.context.__exit__.called))
            lost.set()

        self.backend.on_client_disconnected(on_loss)
        self.screen.monitors = [{}]
        await self.backend.start_capture(self.session)
        await asyncio.wait_for(lost.wait(), 1)
        self.assertFalse(self.backend.list_sessions("room"))
        await self.backend.disconnect(self.session)
        self.assertEqual(events, [(self.session, VideoSessionState.ENDED, True)])

    async def test_disconnect_is_terminal_and_idempotent(self) -> None:
        calls = []
        self.backend.on_client_disconnected(calls.append)
        await self.backend.disconnect(self.session)
        await self.backend.disconnect(self.session)
        self.assertEqual(calls, [self.session])
        with self.assertRaises(RuntimeError):
            await self.backend.start_capture(self.session)
        self.screen.grab.assert_not_called()

    async def test_scaling_preserves_a_change_in_the_green_channel(self) -> None:
        module = MagicMock(spec=["MSS"])
        display = module.MSS.return_value.__enter__.return_value
        display.monitors = self.screen.monitors
        black = SimpleNamespace(rgb=bytes(48), width=4, height=4)
        green = SimpleNamespace(rgb=bytes([0, 255, 0]) * 16, width=4, height=4)
        display.grab.side_effect = chain([black], repeat(green))
        with patch("roomkit_providers.video._screen._import_mss", return_value=module):
            backend = ScreenCaptureBackend(fps=60, scale=0.75, diff_threshold=0.05)
        self.addAsyncCleanup(backend.close)
        session = await backend.connect("room", "participant", "display")
        backend.on_video_received(lambda _, frame: self.frames.put_nowait(frame))
        await backend.start_capture(session)
        first = await asyncio.wait_for(self.frames.get(), 2)
        self.assertEqual((first.width, first.height), (3, 3))
        second = await asyncio.wait_for(self.frames.get(), 2)
        self.assertEqual(second.data, bytes([0, 255, 0]) * 9)

    async def test_screen_read_error_releases_and_allows_callback_to_close(self) -> None:
        self.screen.grab.side_effect = RuntimeError("monitor gone")
        closed = asyncio.Event()

        async def end(_session):
            await asyncio.gather(self.backend.close())
            closed.set()

        self.backend.on_client_disconnected(end)
        with self.assertLogs(level="ERROR"):
            await self.backend.start_capture(self.session)
            await asyncio.wait_for(closed.wait(), 2)
        self.context.__exit__.assert_called_once()
        self.assertIsNone(self.backend.get_session(self.session.id))


class CameraTests(unittest.IsolatedAsyncioTestCase):
    async def test_failed_reader_releases_device_before_its_one_notification(self) -> None:
        from roomkit_providers.video import LocalVideoBackend

        device = MagicMock()
        device.read.return_value = (False, None)
        with patch("roomkit_providers.video._local._import_cv2") as library:
            library.return_value.VideoCapture.return_value = device
            backend = LocalVideoBackend()
        self.addAsyncCleanup(backend.close)
        session = await backend.connect("room", "participant", "webcam")
        lost = asyncio.Event()
        events = []

        def notify(disconnected):
            events.append((disconnected.id, disconnected.state, device.release.call_count))
            lost.set()

        backend.on_client_disconnected(notify)
        await backend.start_capture(session)
        await asyncio.wait_for(lost.wait(), 2)
        await backend.disconnect(session)
        self.assertEqual(events, [(session.id, VideoSessionState.ENDED, 1)])
        device.release.assert_called_once()
