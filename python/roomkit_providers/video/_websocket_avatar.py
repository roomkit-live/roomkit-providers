"""WebSocket avatar provider — remote GPU inference.

HTTP for lifecycle (start/stop), WebSocket for real-time
audio → video streaming with binary frames.

Works with any animation server that speaks the protocol:
  - POST /start     — initialize with reference image + dimensions
  - WS   /ws/stream — stream PCM audio in, receive RGB24 frames out
  - GET  /idle_frame — fetch static idle frame
  - POST /stop      — tear down session

Frame wire format (WS binary + HTTP body)::

    [2B width BE][2B height BE][width × height × 3 bytes RGB24]

Usage::

    from roomkit_providers.video import WebSocketAvatarProvider

    avatar = WebSocketAvatarProvider(base_url="http://gpu-server:8765")
    await avatar.start(image_bytes, width=512, height=512)
    frames = avatar.feed_audio(pcm_chunk, sample_rate=16000)
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import logging
import struct
import threading
from typing import Any

from roomkit.video import AvatarProvider, VideoFrame

from roomkit_providers.realtime._transport import BinaryStream, RealtimeTransport

logger = logging.getLogger("roomkit.video.avatar.websocket")

_HEADER_FMT = "!HH"
_HEADER_SIZE = struct.calcsize(_HEADER_FMT)


class WebSocketAvatarProvider(AvatarProvider):
    """Avatar provider that streams audio/video over WebSocket.

    Connects to a remote animation server via HTTP (lifecycle) and
    a persistent WebSocket (real-time streaming). The server can run
    any model (MuseTalk, Wav2Lip, SadTalker, etc.) as long as it
    implements the expected HTTP+WS protocol.

    Args:
        base_url: URL of the avatar service (e.g. ``http://localhost:8765``).
        timeout: HTTP request timeout in seconds (default 30).
        connect_timeout: TCP connect timeout in seconds (default 5), apart
            from ``timeout``.
        fps: Expected output frame rate (must match the server).
        sample_rate: Audio sample rate sent to server in ``/start`` payload.
    """

    def __init__(
        self,
        base_url: str,
        *,
        timeout: float = 30.0,
        connect_timeout: float = 5.0,
        fps: int = 30,
        sample_rate: int = 16000,
    ) -> None:
        self._transport = RealtimeTransport(base_url, timeout, connect_timeout)
        self._timeout = timeout
        self._fps = fps
        self._sample_rate = sample_rate
        self._ws: BinaryStream | None = None
        self._started = False
        # Guards the audio socket's handoff between a feeding thread and
        # stop(): a socket opened once stop() began is closed, never kept.
        self._ws_guard = threading.Lock()
        # start() and stop() one at a time: each awaits the service between
        # its checks and its changes.
        self._lifecycle = asyncio.Lock()
        self._width = 512
        self._height = 512
        self._idle_frame_cache: VideoFrame | None = None
        self._reference_image: bytes | None = None
        self._idle_error_logged = False

    @property
    def name(self) -> str:
        return "websocket"

    @property
    def fps(self) -> int:
        return self._fps

    @property
    def is_started(self) -> bool:
        return self._started

    async def start(
        self,
        reference_image: bytes,
        *,
        width: int = 512,
        height: int = 512,
    ) -> None:
        async with self._lifecycle:
            await self._start(reference_image, width, height)

    async def _start(self, reference_image: bytes, width: int, height: int) -> None:
        self._width = width
        self._height = height
        self._reference_image = reference_image

        payload = self._build_start_payload()
        try:
            resp = await self._transport.post_async("/start", json=payload)
            resp.raise_for_status()
            self._fps = resp.json().get("fps", self._fps)
            logger.info(
                "WebSocket avatar started (%dx%d @ %dfps)",
                width,
                height,
                self._fps,
            )
        except Exception:
            logger.warning(
                "Avatar service unavailable, retrying on first use",
            )

        self._transport.open()
        self._started = True
        self._idle_frame_cache = None
        self._idle_error_logged = False

    def _build_start_payload(self) -> dict[str, Any]:
        """Build the JSON payload for POST /start."""
        return {
            "reference_image": base64.b64encode(self._reference_image or b"").decode(),
            "width": self._width,
            "height": self._height,
            "sample_rate": self._sample_rate,
        }

    # -- WebSocket connection management ---------------------------------------

    def _ensure_ws(self) -> BinaryStream:
        """Return the persistent WS connection, opening one if needed. Two
        threads that open one at once keep the first, the one stop() closes.

        Raises:
            ConnectionError: The avatar is stopped or stopping: a feed from a
                worker thread during stop() would open a socket nothing
                closes.
        """
        ws = self._ws
        if ws is not None:
            return ws
        if not self._started:
            raise ConnectionError("the avatar is stopped")
        frame_bytes = _HEADER_SIZE + self._width * self._height * 3
        opened = self._transport.stream("/ws/stream", max(1 << 20, frame_bytes))
        with self._ws_guard:
            started = self._started
            if started and self._ws is None:
                self._ws = opened
            ws = self._ws
        if ws is not opened:
            # Stopped meanwhile, or another thread's socket came first.
            opened.close()
        if not started or ws is None:
            raise ConnectionError("the avatar stopped while its socket opened")
        return ws

    def _close_ws(self, stream: BinaryStream) -> None:
        """Close the WS connection (idempotent). It is taken under _ws_guard
        before its close, which waits for the server: a socket another
        thread opens meanwhile is kept, never dropped open."""
        with self._ws_guard:
            if self._ws is not stream:
                return
            self._ws = None
        with contextlib.suppress(Exception):
            stream.close()

    # -- Frame parsing ---------------------------------------------------------

    def _parse_frame(self, data: bytes) -> VideoFrame | None:
        """Parse a binary frame message into a VideoFrame.

        Returns None if the data is too small or pixel count doesn't
        match the declared dimensions.
        """
        if len(data) <= _HEADER_SIZE:
            return None

        w, h = struct.unpack(_HEADER_FMT, data[:_HEADER_SIZE])
        payload = data[_HEADER_SIZE:]
        expected = w * h * 3
        if len(payload) != expected:
            logger.warning(
                "Frame size mismatch: got %d bytes, expected %d (%dx%dx3)",
                len(payload),
                expected,
                w,
                h,
            )
            return None
        return VideoFrame(
            data=payload,
            codec="raw_rgb24",
            width=w,
            height=h,
            keyframe=True,
        )

    def _recv_frames(self, stream: BinaryStream) -> list[VideoFrame]:
        """Read frames from WS until the server sends an empty done message."""
        frames: list[VideoFrame] = []
        while True:
            try:
                msg = stream.socket.recv(timeout=self._timeout)
            except Exception:
                self._close_ws(stream)
                break
            if not isinstance(msg, bytes) or len(msg) == 0:
                break
            frame = self._parse_frame(msg)
            if frame is not None:
                frames.append(frame)
        return frames

    # -- Audio streaming -------------------------------------------------------

    def _stream_audio(self, pcm_data: bytes) -> list[VideoFrame]:
        """Send audio over persistent WS and receive frames."""
        stream = self._ensure_ws()
        try:
            stream.socket.send(pcm_data)
        except Exception:
            self._close_ws(stream)
            raise
        return self._recv_frames(stream)

    def feed_audio(
        self,
        pcm_data: bytes,
        sample_rate: int = 16000,
    ) -> list[VideoFrame]:
        """Send audio to server, receive frames via persistent WebSocket."""
        if not self._started:
            return []
        try:
            return self._stream_audio(pcm_data)
        except Exception:
            # Connection lost — reconnect and retry once
            try:
                return self._stream_audio(pcm_data)
            except Exception:
                logger.debug("WebSocket feed_audio failed after reconnect", exc_info=True)
                self._try_restart()
                return []

    # -- Server recovery -------------------------------------------------------

    def _try_restart(self) -> None:
        """Re-POST /start if the server was restarted; never once stopping."""
        if not self._started or self._reference_image is None:
            return
        try:
            resp = self._transport.request("POST", "/start", json=self._build_start_payload())
            resp.raise_for_status()
            logger.info("Re-connected to avatar server after restart")
        except Exception:
            logger.debug("Re-start failed", exc_info=True)

    # -- Idle frame ------------------------------------------------------------

    def get_idle_frame(self) -> VideoFrame | None:
        if not self._started:
            return None
        if self._idle_frame_cache is not None:
            return self._idle_frame_cache
        try:
            resp = self._transport.request("GET", "/idle_frame")
            if not resp.is_success:
                self._try_restart()
                resp = self._transport.request("GET", "/idle_frame")
            resp.raise_for_status()
            frame = self._parse_frame(resp.content)
            if frame is not None:
                self._idle_frame_cache = frame
            return frame
        except Exception:
            if not self._idle_error_logged:
                logger.warning("Failed to fetch avatar idle frame")
                self._idle_error_logged = True
            return None

    # -- Flush & stop ----------------------------------------------------------

    def flush(self) -> list[VideoFrame]:
        """Signal the server to flush remaining buffered frames."""
        stream = self._ws
        if not self._started or stream is None:
            return []
        try:
            stream.socket.send(b"")
            return self._recv_frames(stream)
        except Exception:
            logger.debug("Flush failed", exc_info=True)
            self._close_ws(stream)
            return []

    async def stop(self) -> None:
        """Stop the avatar, once a start() under way has ended."""
        async with self._lifecycle:
            await self._stop()

    async def _stop(self) -> None:
        # Stopping from here: a feed in a worker thread opens no socket again.
        with self._ws_guard:
            self._started = False
            ws, self._ws = self._ws, None
        if ws is not None:
            # A sync close waits up to its close_timeout for the server's
            # answer: off the loop.
            with contextlib.suppress(Exception):
                await asyncio.to_thread(ws.close)
        if self._transport.client is not None:
            with contextlib.suppress(Exception):
                await self._transport.post_async("/stop")
            await self._transport.close()
        self._idle_frame_cache = None
        self._reference_image = None
        logger.info("WebSocket avatar stopped")
