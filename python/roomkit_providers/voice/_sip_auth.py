"""Application hooks for native SIP admission."""

from __future__ import annotations

import asyncio
import inspect
from collections.abc import Awaitable, Callable
from typing import Any

from ._call_media import Calls
from ._sip_types import logger

__all__ = ["AuthResolver", "InviteFilter", "InviteFilterDecision", "SIPAuthMixin"]


# Callback consulted per authentication attempt. Receives the username
# from the digest credentials and returns the matching password, or
# ``None`` to try the static table. Synchronous so it can run inside the SIP message
# loop — back the resolver with an in-memory cache when the source of
# truth is a database.
AuthResolver = Callable[[str], str | None]


# Pre-accept rejection decision. ``None`` means accept (proceed to SDP +
# 200 OK); a ``(status_code, reason_phrase)`` tuple means reject the
# INVITE with that 4xx/5xx response *before* the dialog is confirmed —
# the carrier never sees a 200 OK. Use 403 / 404 / 488 for the common
# "no route", "no permission", "no codec" cases respectively.
InviteFilterDecision = tuple[int, str] | None

InviteFilter = Callable[[Any], InviteFilterDecision | Awaitable[InviteFilterDecision]]


class SIPAuthMixin:
    """Resolve credentials and filter incoming calls before answering."""

    _calls: Calls
    _auth_users: dict[str, str] | None
    _auth_resolver: AuthResolver | None
    _invite_filter: InviteFilter | None
    _invite_tasks: set[asyncio.Task[None]]
    _closing: bool
    _user_agent: str | None

    def set_auth_resolver(self, resolver: AuthResolver | None) -> None:
        self._auth_resolver = resolver
        self._configure()

    def set_invite_filter(self, invite_filter: InviteFilter | None) -> None:
        if invite_filter is not None:
            try:
                import aiosipua
            except ImportError as exc:
                raise ImportError("SIP invite filters require roomkit-providers[sip]") from exc
            self._incoming_api = aiosipua
        self._invite_filter = invite_filter
        self._configure()

    def _configure(self) -> None:
        self._calls.transport.configure(
            self._auth_resolver is not None, self._invite_filter is not None
        )

    def _admit(self, event: Any) -> None:
        if event.kind() == "resolve":
            if self._auth_resolver is not None:
                try:
                    event.resolve(self._auth_resolver(event.id()))
                except Exception:
                    # Dropping the unanswered request rejects the call. Resolver
                    # exceptions may contain private credentials.
                    logger.warning("SIP credential lookup failed")
            return
        if len(self._invite_tasks) >= 128 or self._invite_filter is None:
            event.decide((503, "Service Unavailable"))
            return
        task = asyncio.create_task(self._check_invite(event), name="roomkit-invite-filter")
        self._invite_tasks.add(task)
        task.add_done_callback(self._invite_tasks.discard)

    async def _check_invite(self, event: Any) -> None:
        # Keep the public IncomingCall input for application routing hooks.
        # The call has no transport. Only Rust may answer the transaction.
        try:
            sip = self._incoming_api

            request = sip.SipMessage.parse(event.data())
            call = sip.IncomingCall(
                dialog=sip.create_dialog_from_request(request),
                invite=request,
                sdp_offer=sip.parse_sdp(request.text) if request.body else None,
                source_addr=event.peer(),
                user_agent=self._user_agent,
            )
            if self._invite_filter is None or self._closing:
                event.decide((503, "Service Unavailable"))
                return
            async with asyncio.timeout(30):
                result = self._invite_filter(call)
                if inspect.isawaitable(result):
                    result = await result
            event.decide(result)
        except Exception:
            logger.warning("SIP invite filter failed")
            event.decide((500, "Server Internal Error"))

    def has_auth(self) -> bool:
        return bool(self._auth_users) or self._auth_resolver is not None

    async def register(
        self,
        registrar_addr: tuple[str, int],
        *,
        username: str,
        password: str,
        domain: str | None = None,
        expires: int = 300,
    ) -> None:
        await self._calls.transport.register(
            await self._endpoint(registrar_addr), username, password, domain, expires
        )
