"""Private linked-device storage. No QR, device key or account in app settings."""

from __future__ import annotations

import asyncio
import io
import re
import unicodedata
from pathlib import Path

import segno

from ._native import Session


class WhatsAppDevice:
    """Snapshot the selected account so a later relink can't redirect an approval."""

    def __init__(self, directory: Path, *, device_name: str = "RoomKit") -> None:
        self._device_name = device_name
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

    def connect(self) -> Session:
        if not self.account or WhatsAppDevice(self.directory).account != self.account:
            raise RuntimeError("Link the WhatsApp account again")
        return Session(self.directory, self.account, device_name=self._device_name)

    @property
    def contacts_loaded(self) -> bool:
        return self._contacts is not None

    async def load_contacts(self) -> None:
        """Fetch once per device instance when the host enables contact search."""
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
        if not parts:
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
