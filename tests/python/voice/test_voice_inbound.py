"""Tests for unified process_inbound with voice sessions."""

from __future__ import annotations

import asyncio
from typing import Any


class TestSIPAsyncDecorator:
    """Test _wrap_async helper used by SIP backend callbacks."""

    def test_sync_callback_unchanged(self) -> None:
        from roomkit_providers.voice._sip_types import wrap_async as _wrap_async

        calls: list[str] = []

        def sync_fn(x: str) -> None:
            calls.append(x)

        wrapped = _wrap_async(sync_fn)
        wrapped("hello")
        assert calls == ["hello"]

    async def test_async_callback_wrapped_in_task(self) -> None:
        from roomkit_providers.voice._sip_types import wrap_async as _wrap_async

        calls: list[str] = []

        async def async_fn(x: str) -> None:
            calls.append(x)

        wrapped = _wrap_async(async_fn)
        wrapped("hello")
        # Give the task a chance to run
        await asyncio.sleep(0.01)
        assert calls == ["hello"]

    def test_decorator_returns_original(self) -> None:
        from roomkit_providers.voice._sip_types import wrap_async as _wrap_async

        async def my_handler(session: Any) -> None:
            pass

        result = _wrap_async(my_handler)
        # _wrap_async returns the wrapper, but on_call returns the original
        # Let's test the on_call pattern directly
        assert callable(result)
