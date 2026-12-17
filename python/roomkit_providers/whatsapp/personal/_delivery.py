"""Delivery results for one-shot sends and sends on a running text session."""

import asyncio
from collections.abc import Callable

from roomkit.models import ProviderResult

from ..._native import _WhatsAppPendingText as PendingText


def refuse(reason: str) -> ProviderResult:
    return ProviderResult(success=False, error=reason, metadata={"retryable": False})


async def await_send(
    pending: PendingText, stopped: Callable[[], bool] | None = None, *, deadline: float = 35
) -> ProviderResult:
    try:
        async with asyncio.timeout(deadline):
            while (outcome := pending.poll()) is None:  # noqa: ASYNC110 - native worker
                if stopped is not None and stopped():
                    return refuse("whatsapp_unconfirmed")
                await asyncio.sleep(0.02)
    except TimeoutError:
        return refuse("whatsapp_unconfirmed")
    finally:
        pending.cancel()
    status, message_id = outcome
    if not message_id or status not in ("acknowledged", "acknowledged_partial"):
        return refuse(f"whatsapp_{status}")
    return ProviderResult(
        success=True,
        provider_message_id=message_id,
        metadata={"sent_message_ids": [message_id], "status": status},
    )
