"""A RoomKit email provider over any email provider of the contract (RFC
Appendix A.2).

What RoomKit asks of an email provider is translated here, once, for every
email provider the native module holds: the event crosses as JSON with the
recipient, the sender and the subject; the result comes back as RoomKit's
``ProviderResult``, a refusal among them; an error the provider raised in
place of a result as RoomKit's ``ProviderError``. How long the provider's
request took, when it measured one, is written on the telemetry RoomKit's
channel hands the provider (``roomkit.delivery.send_ms``), as RoomKit's own
providers write it.
"""

from __future__ import annotations

from contextlib import suppress
from typing import Any, ClassVar, Self

from pydantic import BaseModel
from roomkit.models.delivery import ProviderResult
from roomkit.models.event import RoomEvent
from roomkit.providers.email import EmailProvider as RoomKitEmailProvider
from roomkit.telemetry.noop import NoopTelemetryProvider

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled


class Provider[C: BaseModel](RoomKitEmailProvider):
    """A RoomKit email provider over an email provider the native module
    holds.

    Its name comes from the native provider, read once, when it is built. A
    vendor's class is one statement, which names its configuration::

        class Vendor(Provider[VendorConfig | RoomKitVendorConfig], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("an email provider's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(self, config: C) -> None:
        # From here on no frame holds the configuration as it shows itself.
        config = Veiled(config, type(self)._configured_by)
        if not config.taken():
            raise TypeError(
                "config must be the provider's own configuration, or RoomKit's of the same "
                "provider: one derived from either belongs to another provider"
            )
        _process.enter()
        with failing_as_roomkit():
            native = config.native_email()
        self._config = config.held()
        self._hold(native)

    @classmethod
    def _over(cls, native: _native._EmailProvider) -> Self:
        """A provider over a native provider already built: for the tests of
        the crossing, which script one."""
        provider = cls.__new__(cls)
        provider._hold(native)
        return provider

    def _hold(self, native: _native._EmailProvider) -> None:
        """Hold `native`, and the name it gives itself."""
        self._native = native
        self._name = native.name

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of."""
        return self._name

    async def send(
        self,
        event: RoomEvent,
        to: str,
        from_: str | None = None,
        subject: str | None = None,
    ) -> ProviderResult:
        """Send ``event`` to ``to``, from ``from_`` and under ``subject``,
        each None where the channel names none: what the vendor makes of
        that is its own, as RoomKit's provider of the vendor makes it."""
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.send(event.model_dump_json(), to, from_, subject)
            # A provider may measure its request and fail after it: the
            # measure is written first, as RoomKit's own providers write it.
            self._measured(send_ms)
            if isinstance(given, BaseException):
                raise given
        return ProviderResult.model_validate_json(given)

    def _measured(self, send_ms: float | None) -> None:
        """Writes how long the provider's request took, when it measured
        one, on the telemetry RoomKit's channel handed the provider."""
        if send_ms is None:
            return
        telemetry = getattr(self, "_telemetry", None) or NoopTelemetryProvider()
        telemetry.record_metric(
            "roomkit.delivery.send_ms",
            send_ms,
            unit="ms",
            attributes={"provider": self._name},
        )

    async def close(self) -> None:
        """Release what the provider holds. It never raises: where nothing
        can be released any more, in a forked child or once the interpreter
        is exiting, it does nothing."""
        if _process.forked():
            return
        _process.start()
        with suppress(RuntimeError):
            await self._native.close()
