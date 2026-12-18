"""One RoomKit line, with a bounded, real-time PCM bridge."""

from __future__ import annotations

import asyncio
import inspect
import logging
import re
import time
from collections.abc import AsyncIterator, Callable
from typing import TYPE_CHECKING, Any
from uuid import uuid4

from roomkit.voice import (
    AudioChunk,
    AudioFrame,
    LinearResamplerProvider,
    VoiceBackend,
    VoiceCapability,
    VoiceSession,
    VoiceSessionState,
)

from ..._native import _WhatsAppSession as Session
from .device import WhatsAppDevice

if TYPE_CHECKING:
    from .video import _CallVideo

logger = logging.getLogger(__name__)
_incoming_log = logger.getChild("incoming")
_RATE = 16000
_FRAME = 960 * 2  # One Opus input frame, 60 ms of mono signed PCM16.
_PERIOD = 0.060
_LIMIT = 16 * _FRAME


async def _wait_native(check: Callable[[], bool]) -> None:
    """The native worker never calls Python, including during shutdown."""
    while not check():  # noqa: ASYNC110 - no Python event from the Rust runtime
        await asyncio.sleep(0.02)


def _subscribe(callbacks: dict[object, Callable], callback: Callable) -> Callable[[], None]:
    # Each subscription owns its registration, even for a repeated callback.
    key = object()
    callbacks[key] = callback

    def unsubscribe() -> None:
        callbacks.pop(key, None)

    return unsubscribe


async def _notify(callbacks: dict[object, Callable], *args: Any) -> None:
    for callback in tuple(callbacks.values()):
        result = callback(*args)
        if inspect.isawaitable(result):
            await result


class WhatsAppVoiceBackend(VoiceBackend):
    """Single-use line for an approved outbound call or a direct inbound audio offer."""

    name = "whatsapp-personal"
    capabilities = VoiceCapability.INTERRUPTION
    supports_playback_callback = True

    def __init__(
        self, device: WhatsAppDevice, *, can_dial: Callable[[], bool] | None = None
    ) -> None:
        self._can_dial = can_dial
        self._device = device
        self._client: Session | None = None
        self._offer: tuple[Session, int, str, bool] | None = None
        self._video: _CallVideo | None = None
        self._ready: dict[object, Callable] = {}
        self._session: VoiceSession | None = None
        self._pump: asyncio.Task[None] | None = None
        self._incoming: dict[object, Callable] = {}
        self._played: dict[object, Callable] = {}
        self._disconnected: dict[object, Callable] = {}
        self._out = bytearray()
        self._generation = 0
        self._drain_at = 0.0
        self._drained = asyncio.Event()
        self._drained.set()
        self._flush = False
        self._closed = False
        self.failure_reason: str | None = None

    @property
    def hangup_status(self) -> str | None:
        """Delivery of the WhatsApp hangup signal, independent of the call transcript."""
        status = getattr(self._client, "hangup_status", None)
        return status if isinstance(status, str) else None

    def _failed(self, stage: str, fallback: str) -> None:
        # The native worker exposes only fixed error codes. SDK exceptions
        # can contain the dialed number, device identifiers or server data.
        reason = getattr(self._client, "failure", None)
        self.failure_reason = reason if isinstance(reason, str) else fallback
        logger.warning("WhatsApp call failed stage=%s reason=%s", stage, self.failure_reason)

    def set_invite_filter(self, callback: Callable) -> None:
        """Incoming calls require explicit poll_incoming and answer on a fresh line."""

    def on_call_disconnected(self, callback: Callable) -> Callable[[], None]:
        return _subscribe(self._disconnected, callback)

    on_client_disconnected = on_call_disconnected

    def on_session_ready(self, callback: Callable) -> Callable[[], None]:
        return _subscribe(self._ready, callback)

    def on_audio_received(self, callback: Callable) -> Callable[[], None]:
        return _subscribe(self._incoming, callback)

    subscribe_audio_received = on_audio_received

    def on_audio_played(self, callback: Callable) -> Callable[[], None]:
        return _subscribe(self._played, callback)

    def get_codec_rate(self, session_id: str) -> int:
        return _RATE

    def get_session(self, session_id: str) -> VoiceSession | None:
        if self._session and self._session.id == session_id:
            return self._session
        return None

    def list_sessions(self, room_id: str) -> list[VoiceSession]:
        return [self._session] if self._session and self._session.room_id == room_id else []

    def poll_incoming(self) -> str | None:
        """Listen on the device's running text source. Each poll discards the last offer.

        Authorize the returned E.164 number or WhatsApp LID before calling answer.
        Ignoring an offer leaves the other linked devices free to answer.
        """
        if self._closed or self._client:
            raise RuntimeError("WhatsApp line already used")
        self._offer = None
        source = self._device._text
        if source is None:
            return None
        if self._video is not None:
            offer = source.read_av_call()
        else:
            audio = source.read_call()
            offer = (*audio, False) if audio else None
        # Only static codes from the native queue. Never log the offer or its sender.
        if isinstance(event := source.read_call_event(), str):
            _incoming_log.info("WhatsApp inbound event=%s", event)
        if offer:
            ticket, sender, video = offer
            self._offer = source, ticket, sender, video
            return sender
        return None

    async def answer(self, *, caller: str, room_id: str, channel_id: str) -> VoiceSession:
        """Accept this line's last live offer without opening another device."""
        offer, self._offer = self._offer, None
        if self._closed or self._client or not offer or caller != offer[2]:
            raise RuntimeError("No matching WhatsApp offer")
        source, ticket, _, video = offer
        if source is not self._device._text or source.account != self._device._linked_account():
            raise RuntimeError("WhatsApp source changed")
        try:
            client = self._client = (
                source.answer_video_call(ticket) if video else source.answer_call(ticket)
            )
            async with asyncio.timeout(20):
                await _wait_native(lambda: client.state not in {"connecting", "ready", "dialing"})
                if client.state != "answered":
                    raise RuntimeError("WhatsApp call ended before media connected")
        except BaseException as exc:
            if isinstance(exc, Exception):
                self._failed(
                    "answer", "answer_timeout" if isinstance(exc, TimeoutError) else "answer_failed"
                )
            await self.close()
            raise
        return self._connected(client, room_id, channel_id, "whatsapp-caller", video)

    async def start(self) -> None:
        if self._closed or self._client or self._offer:
            raise RuntimeError("WhatsApp line already used")
        logger.info("WhatsApp call connecting linked device")
        try:
            client = self._client = self._device.connect()
            async with asyncio.timeout(45):
                await _wait_native(lambda: client.state != "connecting")
                if client.state != "ready":
                    raise RuntimeError("Check the WhatsApp link in Phone settings")
            logger.info("WhatsApp linked device ready")
        except BaseException as exc:
            if isinstance(exc, Exception):
                self._failed(
                    "connect",
                    "link_timeout" if isinstance(exc, TimeoutError) else "link_unavailable",
                )
            await self.close()
            raise

    async def dial(
        self,
        *,
        to_uri: str,
        room_id: str,
        channel_id: str,
        timeout: float,  # noqa: ASYNC109 - RoomKitTelephonyBackend.dial contract
        video: bool = False,
    ) -> VoiceSession:
        if video and self._video is None:
            raise ValueError("Video calls require WhatsAppVideoBackend")
        client = self._client
        if self._closed or not client or self._session:
            raise RuntimeError("WhatsApp line unavailable")
        if not re.fullmatch(r"\+[1-9][0-9]{1,14}", to_uri):
            raise ValueError("Use an international number")
        try:
            # A slow device reconnect can outlive the originating conversation.
            if self._can_dial is not None and not self._can_dial():
                raise RuntimeError("Phone access has ended")
            if video:
                client.dial_video(to_uri)
            else:
                client.dial(to_uri)
            logger.info("WhatsApp call setup started")
            async with asyncio.timeout(timeout):
                await _wait_native(lambda: client.state != "ready")
                if client.state == "dialing":
                    logger.info("WhatsApp offer sent, waiting for media")
                    await _wait_native(lambda: client.state != "dialing")
                if client.state != "answered":
                    raise RuntimeError("WhatsApp call ended before media connected")
        except TimeoutError as exc:
            sent = client.state == "dialing"
            self._failed("dial", "no_answer" if sent else "setup_timeout")
            await self.close()
            if sent:
                raise
            # roomkit-tools reserves TimeoutError for a call awaiting pickup.
            raise RuntimeError("WhatsApp call setup timed out") from exc
        except BaseException as exc:
            if isinstance(exc, Exception):
                self._failed(
                    "dial", "ended_before_media" if client.state == "ended" else "dial_failed"
                )
            await self.close()
            raise
        return self._connected(client, room_id, channel_id, "whatsapp-recipient", video)

    def _connected(
        self, client: Session, room_id: str, channel_id: str, participant: str, video: bool
    ) -> VoiceSession:
        logger.info("WhatsApp call media connected")
        self._session = VoiceSession(
            id=uuid4().hex,
            room_id=room_id,
            participant_id=participant,
            channel_id=channel_id,
            state=VoiceSessionState.ACTIVE,
            metadata={"transport_sample_rate": _RATE, "answered_at": time.monotonic()},
        )
        if video and self._video is not None:
            self._session.metadata["has_video"] = True
            self._video.start_call(self._session, client)
        for callback in tuple(self._ready.values()):
            try:
                callback(self._session)
            except Exception:
                logger.exception("WhatsApp session ready callback failed")
        self._pump = asyncio.create_task(self._media(client, self._session))
        return self._session

    async def _media(self, client: Session, session: VoiceSession) -> None:
        next_frame = time.monotonic()
        partial_since = 0.0
        try:
            while client.state == "answered" and not self._closed:
                while (pcm := client.read()) is not None:
                    if pcm:
                        await _notify(self._incoming, session, AudioFrame(pcm, _RATE))
                now = time.monotonic()
                if self._out:
                    partial_since = partial_since or now
                else:
                    partial_since = 0.0
                if now >= next_frame:
                    send = bool(self._out) and (
                        len(self._out) >= _FRAME or self._flush or now - partial_since >= _PERIOD
                    )
                    pcm = bytes(self._out[:_FRAME]).ljust(_FRAME, b"\0") if send else bytes(_FRAME)
                    if client.write(pcm):
                        next_frame = max(next_frame + _PERIOD, now + _PERIOD / 2)
                        if send:
                            del self._out[:_FRAME]
                            partial_since = 0.0
                            self._flush = self._flush and bool(self._out)
                            self._drain_at = now + _PERIOD
                            await _notify(self._played, session, AudioFrame(pcm, _RATE))
                if not self.is_playing(session):
                    self._drained.set()
                if self._video is not None:
                    self._video.poll()
                await asyncio.sleep(0.01)
        finally:
            if client.state in {"failed", "locked", "replaced", "unlinked"}:
                self._failed("media", "call_disconnected")
            self._drained.set()
            if self._session is session:
                self._session = None
                session.state = VoiceSessionState.ENDED
                if self._video is not None:
                    self._video.end_call(session.id)
                client.close()
                await _notify(self._disconnected, session)

    async def send_audio(
        self, session: VoiceSession, audio: bytes | AsyncIterator[AudioChunk]
    ) -> None:
        generation = self._generation

        async def enqueue(data: bytes) -> None:
            for start in range(0, len(data), _FRAME):
                piece = data[start : start + _FRAME]
                while self._session is session and generation == self._generation:
                    if len(self._out) + len(piece) <= _LIMIT:
                        self._drained.clear()
                        self._out.extend(piece)
                        break
                    await asyncio.sleep(0.01)
                else:
                    return

        if isinstance(audio, bytes):
            await enqueue(audio)
            return
        resampler = LinearResamplerProvider()
        async for chunk in audio:
            if self._session is not session or generation != self._generation:
                return
            if not chunk.data:
                continue
            if chunk.format not in ("pcm", "pcm_s16le"):
                raise ValueError("Expected PCM16 from the speech synthesizer")
            frame = AudioFrame(chunk.data, chunk.sample_rate, chunk.channels)
            await enqueue(resampler.resample(frame, _RATE, 1, 2, session.id).data)
        self.end_of_response(session)
        await self.wait_playback(session)

    def end_of_response(self, session: VoiceSession) -> None:
        if self._session is session and self._out:
            self._flush = True

    async def cancel_audio(self, session: VoiceSession) -> bool:
        if self._session is not session:
            return False
        self._generation += 1
        self._out.clear()
        self._flush = False
        return True

    def is_playing(self, session: VoiceSession) -> bool:
        return self._session is session and (bool(self._out) or time.monotonic() < self._drain_at)

    async def wait_playback(self, session: VoiceSession) -> bool:
        self.end_of_response(session)
        if self._session is session:
            await self._drained.wait()
        return True

    async def disconnect(self, session: VoiceSession) -> None:
        if self._session is session:
            await self.close()

    async def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        self._offer = None
        if self._client:
            self._client.close()
        if self._session:
            self._session.state = VoiceSessionState.ENDED
            if self._video is not None:
                self._video.end_call(self._session.id)
            self._session = None
        self._out.clear()
        if self._pump and self._pump is not asyncio.current_task():
            self._pump.cancel()
            await asyncio.gather(self._pump, return_exceptions=True)
        client = self._client
        if client:
            # SDK termination and persistence have separate time budgets.
            async with asyncio.timeout(18):
                await _wait_native(lambda: client.finished)
            if status := self.hangup_status:
                if status in {"acknowledged", "sent", "already_ended"}:
                    logger.info("WhatsApp hangup status=%s", status)
                else:
                    logger.warning("WhatsApp hangup delivery unconfirmed status=%s", status)
