"""Private linked-device storage. No QR, device key or account in app settings."""

from __future__ import annotations

import asyncio
import io
import re
import unicodedata
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from dataclasses import dataclass
from pathlib import Path

import segno
from roomkit.models import ProviderResult

from ..._native import _WhatsAppSession as Session
from . import _delivery


@dataclass(frozen=True, slots=True, repr=False)
class WhatsAppGroup:
    """Directory entry. The server may omit the subject or the membership count."""

    jid: str
    name: str | None
    size: int | None
    is_community: bool


@dataclass(frozen=True, slots=True, repr=False)
class WhatsAppGroupParticipant:
    """Member with the JID supplied by WhatsApp, including hidden-number LIDs."""

    jid: str
    is_admin: bool
    is_super_admin: bool


@dataclass(frozen=True, slots=True, repr=False)
class WhatsAppGroupMetadata(WhatsAppGroup):
    """Details for one group. WhatsApp may return only part of the membership."""

    description: str | None
    is_announcement: bool
    participants: tuple[WhatsAppGroupParticipant, ...]


class WhatsAppDevice:
    """Snapshot the selected account so a later relink can't redirect an approval."""

    def __init__(self, directory: Path, *, device_name: str = "RoomKit") -> None:
        self._device_name = device_name
        self._text: Session | None = None
        self._contacts: list[tuple[str, str]] | None = None
        self.directory = directory
        self._marker = directory / "account"
        self.account: str | None = None
        if (directory / "device.db").is_file() and self._marker.is_file():
            number = self._marker.read_text(encoding="ascii")
            if re.fullmatch(r"[1-9][0-9]{1,14}", number):
                self.account = number

    @property
    def label(self) -> str | None:
        return f"WhatsApp · ••••{self.account[-4:]}" if self.account else None

    def pair(self) -> Pairing:
        if self.directory.is_symlink():
            raise OSError("Use a private device directory")
        self.directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.directory.chmod(0o700)
        return Pairing(self, Session(self.directory, device_name=self._device_name))

    def _linked_account(self) -> str:
        if not self.account or WhatsAppDevice(self.directory).account != self.account:
            raise RuntimeError("Link the WhatsApp account again")
        return self.account

    @property
    def line_busy(self) -> bool:
        """Whether a call, send or lookup is borrowing the running text session."""
        return self._text is not None and self._text.line_busy

    async def unlink(self, *, local_only: bool = False) -> None:
        """Revoke this linked device, then reset its private storage.

        Stop the text source first. Use local_only only after explicit consent
        to leave removal from WhatsApp's Linked devices to the account owner.
        """
        if self._text is not None:
            raise BlockingIOError("Stop the WhatsApp text source before unlinking")
        if self._marker.is_symlink():
            raise OSError("Use a private device directory")
        account = self._linked_account()
        session = Session.unlink(
            self.directory, account, device_name=self._device_name, local_only=local_only
        )
        try:
            async with asyncio.timeout(65):
                while not session.finished:  # noqa: ASYNC110 - native worker holds the device lock
                    await asyncio.sleep(0.05)
            if session.state != "closed":
                raise RuntimeError("Could not unlink the WhatsApp device")
            if self._marker.exists():
                if self._marker.read_text(encoding="ascii") != account:
                    raise RuntimeError("The linked WhatsApp account changed")
                self._marker.unlink()
            self.account = None
            self.clear_contacts()
        finally:
            session.close()

    def connect(self) -> Session:
        """Open one call, send or directory lookup, sharing a running text connection."""
        account = self._linked_account()
        if self._text is not None:
            if self._text.account != account:
                raise RuntimeError("Check the WhatsApp link")
            return self._text.open_line()
        return Session(self.directory, account, device_name=self._device_name)

    @asynccontextmanager
    async def _group_query(self, jid: str | None) -> AsyncIterator[Session]:
        account = self._linked_account()
        session = self.connect()
        try:
            async with asyncio.timeout(60):
                while session.state == "connecting":  # noqa: ASYNC110 - native worker
                    await asyncio.sleep(0.05)
                if (
                    session.state != "ready"
                    or session.account != account
                    or self._linked_account() != account
                ):
                    raise RuntimeError("Check the WhatsApp link")
                if jid is None:
                    session.list_groups()
                else:
                    session.load_group_metadata(jid)
                while not session.finished:  # noqa: ASYNC110 - native worker
                    await asyncio.sleep(0.05)
                if self._linked_account() != account:
                    raise RuntimeError("Check the WhatsApp link")
            yield session
        finally:
            session.close()

    async def list_groups(self) -> list[WhatsAppGroup]:
        """Fetch the linked account's groups without requesting participants."""
        async with self._group_query(None) as session:
            rows = session.groups
            if rows is None:
                raise RuntimeError("Cannot load WhatsApp groups")
            return [WhatsAppGroup(*row) for row in rows]

    async def get_group_metadata(self, jid: str) -> WhatsAppGroupMetadata:
        """Fetch one group's details, including member addresses and administrator roles."""
        if not re.fullmatch(r"[0-9]+(?:-[0-9]+)?@g\.us", jid):
            raise ValueError("Invalid WhatsApp group")
        async with self._group_query(jid) as session:
            result = session.group_metadata
            if result is None or result[0][0] != jid:
                raise RuntimeError("Cannot load WhatsApp group details")
            group, description, announcement, members = result
            return WhatsAppGroupMetadata(
                *group,
                description,
                announcement,
                tuple(WhatsAppGroupParticipant(*member) for member in members),
            )

    async def send_text(
        self, to: str, body: str, *, can_send: Callable[[], bool] | None = None
    ) -> ProviderResult:
        """Send one private text without starting an inbound source.

        The host can revoke its approval while the device reconnects. Recheck
        immediately before passing the exact approved text to the SDK.
        """
        if not re.fullmatch(r"\+[1-9][0-9]{1,14}", to):
            return _delivery.refuse("invalid_recipient")
        if not body.strip():
            return _delivery.refuse("empty_message")
        if can_send is not None and not can_send():
            return _delivery.refuse("access_ended")
        try:
            session = self.connect()
        except (OSError, ValueError, RuntimeError):
            return _delivery.refuse("whatsapp_unavailable")
        try:
            async with asyncio.timeout(45):
                while session.state == "connecting":  # noqa: ASYNC110 - native worker
                    await asyncio.sleep(0.05)
            if session.state != "ready" or session.account != self._linked_account():
                return _delivery.refuse("whatsapp_disconnected")
            if can_send is not None and not can_send():
                return _delivery.refuse("access_ended")
            pending = session.send_text_once(to, body)
            return await _delivery.await_send(pending)
        except (OSError, ValueError, RuntimeError, TimeoutError):
            return _delivery.refuse("whatsapp_unavailable")
        finally:
            session.close()
            # Once acknowledged, a slow SQLite flush doesn't undo the send.
            try:
                async with asyncio.timeout(20):
                    while not session.finished:  # noqa: ASYNC110 - native worker
                        await asyncio.sleep(0.02)
            except TimeoutError:
                pass

    def _start_text(
        self,
        *,
        groups: bool,
        live_only: bool,
        self_chat: bool,
        own_group_messages: bool,
        group_media: bool,
        private_media: bool = False,
        delivery_receipts: bool = False,
        offline_grace: int = 0,
    ) -> Session:
        if self._text is not None:
            raise RuntimeError("WhatsApp text source already running")
        self._text = Session(
            self.directory,
            self._linked_account(),
            device_name=self._device_name,
            text_groups=groups,
            live_only=live_only,
            self_chat=self_chat,
            own_group_messages=own_group_messages,
            group_media=group_media,
            **({"private_media": True} if private_media else {}),
            **({"delivery_receipts": True} if delivery_receipts else {}),
            **({"offline_grace": offline_grace} if offline_grace else {}),
        )
        return self._text

    def _release_text(self, session: Session) -> None:
        if self._text is session:
            self._text = None

    @property
    def contacts_loaded(self) -> bool:
        # Desktop conversations may still hold a different snapshot of a
        # device after Settings has unlinked it or switched accounts.
        if self._contacts is not None and self.account:
            try:
                self._linked_account()
            except (OSError, RuntimeError, ValueError):
                self.clear_contacts()
        return self._contacts is not None

    def clear_contacts(self) -> None:
        """Release the conversation's contact snapshot without closing the text source."""
        self._contacts = None

    async def load_contacts(self) -> None:
        """Fetch on demand and reuse the snapshot until the host clears it."""
        if self.contacts_loaded:
            return
        session = self.connect()
        try:
            async with asyncio.timeout(60):
                while session.state == "connecting":  # noqa: ASYNC110 - native worker
                    await asyncio.sleep(0.05)
                session.load_contacts()
                while not session.finished:  # noqa: ASYNC110 - native worker
                    await asyncio.sleep(0.05)
                rows = session.contacts
                if rows is None:
                    raise RuntimeError("Cannot load WhatsApp contacts")
                self._contacts = rows
        finally:
            session.close()

    def find_contacts(self, query: str) -> list[tuple[str, str]]:
        """Match names locally. Never send the directory to a model."""

        def normalized(value: str) -> str:
            return "".join(
                c
                for c in unicodedata.normalize("NFKD", value.casefold())
                if not unicodedata.combining(c)
            )

        parts = normalized(query).split()
        if not parts or not self.contacts_loaded:
            return []
        matches = []
        for label, number in self._contacts or ():
            name = " ".join(
                "".join(c for c in label if not unicodedata.category(c).startswith("C")).split()
            )[:100]
            if name and all(part in normalized(name) for part in parts):
                matches.append((name, number))
                if len(matches) == 50:
                    break
        return matches


class Pairing:
    """Poll from a UI timer. Only publish the link after the SDK flush succeeds."""

    def __init__(self, device: WhatsAppDevice, session: Session) -> None:
        self._device = device
        self._session = session
        self._number: str | None = None
        self._cancelled = False

    def poll(self) -> str:
        if self._cancelled:
            return "cancelled"
        state = self._session.state
        if self._number is not None:
            if not self._session.finished:
                return "saving"
            if state != "closed":
                return "failed"
            self._device._marker.write_text(self._number, encoding="ascii")
            self._device.account = self._number
            return "linked"
        if state == "ready":
            number = self._session.account
            if not number or not re.fullmatch(r"[1-9][0-9]{1,14}", number):
                return "failed"
            self._number = number
            self._session.close()
            return "saving"
        if state in ("qr", "unlinked"):
            # The previous device was revoked from WhatsApp.
            self._device._marker.unlink(missing_ok=True)
            self._device.account = None
        return state

    def qr_png(self) -> bytes | None:
        """Render locally with an integral scale and the standard quiet zone."""
        code = self._session.qr
        if not code:
            return None
        stream = io.BytesIO()
        qr = segno.make_qr(code, error="l", boost_error=False)
        qr.save(stream, kind="png", scale=max(3, 400 // qr.symbol_size()[0]))
        return stream.getvalue()

    def close(self) -> None:
        self._cancelled = True
        self._session.close()
