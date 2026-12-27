"""Connect one native session per RoomKit caller and dispatch on its asyncio loop."""

from __future__ import annotations

import asyncio
import json
from contextlib import suppress
from dataclasses import dataclass, field
from typing import Any, ClassVar

import roomkit.voice.realtime as realtime
from roomkit.providers.ai import AIImagePart, AITextPart, CutArguments, ModelInfo, ProviderError
from roomkit.voice import VoiceInfo, VoiceSession, VoiceSessionState
from roomkit.voice.realtime import RealtimeVoiceProvider, VoiceInjectionResult

from .. import _native, _process
from ..llm._config import secret_members
from ..llm._failure import failing_as_roomkit
from ._config import Config


@dataclass(slots=True)
class _Call:
    session: VoiceSession
    native: _native._RealtimeSession
    receiver: asyncio.Task[Any] | None = None
    responding: bool = False
    tools: set[asyncio.Task[Any]] = field(default_factory=set)


class Provider[C: Config](RealtimeVoiceProvider):
    """Bridge a native realtime provider to RoomKit's session and callback API."""

    _configured_by: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config] | None = None) -> None:
        super().__init_subclass__()
        if config is not None:
            cls._configured_by = config

    def __init__(self, config: C) -> None:
        super().__init__()
        _process.enter()
        own = self._configured_by
        if type(config) is not own:
            raise TypeError("expected a configuration for this realtime voice provider")
        secrets = {name: getattr(config, name) for name in secret_members(own)}
        self._factory = _native._RealtimeProvider(own._vendor, config.model_dump_json(), secrets)
        self._name, self._model, self._full_duplex = self._factory.info()
        (
            self._integrator,
            self._tools,
            self._reconfigure,
            self._images,
            self._raw_events,
            self._concurrent_tools,
        ) = self._factory.capabilities()
        self._draining: dict[asyncio.Event, set[asyncio.Task[Any] | None]] = {}
        self._calls: dict[str, _Call] = {}

    @property
    def name(self) -> str:
        return self._name

    @property
    def model_name(self) -> str:
        return self._model

    @property
    def full_duplex(self) -> bool:
        return self._full_duplex

    @property
    def supports_integrator_delegation(self) -> bool:
        return self._integrator

    @property
    def supports_tools(self) -> bool:
        return self._tools

    @property
    def supports_mid_session_reconfigure(self) -> bool:
        return self._reconfigure

    @classmethod
    def available_voices(cls) -> list[VoiceInfo]:
        catalog = _native._RealtimeProvider.catalog(cls._configured_by._vendor, True)
        return [VoiceInfo.model_validate(row) for row in json.loads(catalog)]

    async def list_voices(self) -> list[VoiceInfo]:
        """Ask the native client for account voices or the offline catalog."""
        _process.start()
        with failing_as_roomkit():
            catalog = await self._factory.live_voices()
        return [VoiceInfo.model_validate(row) for row in json.loads(catalog)]

    @classmethod
    def available_models(cls) -> list[ModelInfo]:
        catalog = _native._RealtimeProvider.catalog(cls._configured_by._vendor, False)
        return [ModelInfo.model_validate(row) for row in json.loads(catalog)]

    def _current(self, session: VoiceSession) -> _Call | None:
        _process.enter()
        call = self._calls.get(session.id)
        return call if call and call.session is session else None

    def is_responding(self, session_id: str) -> bool:
        call = self._calls.get(session_id)
        return call is not None and (call.responding or call.native.responding())

    async def connect(
        self,
        session: VoiceSession,
        *,
        system_prompt: str | None = None,
        voice: str | None = None,
        tools: list[dict[str, Any]] | None = None,
        temperature: float | None = None,
        input_sample_rate: int = 16000,
        output_sample_rate: int = 24000,
        server_vad: bool = True,
        provider_config: dict[str, Any] | None = None,
    ) -> None:
        self._refuse_session_id_in_use(session, held=session.id in self._calls)
        options = json.dumps(
            dict(
                system_prompt=system_prompt,
                voice=voice,
                tools=tools,
                temperature=temperature,
                input_sample_rate=input_sample_rate,
                output_sample_rate=output_sample_rate,
                server_vad=server_vad,
                provider_config=provider_config,
            ),
            allow_nan=False,
        )
        _process.start()
        native = self._factory.session(
            session.id, session.room_id, session.participant_id, session.channel_id
        )
        call = self._calls[session.id] = _Call(session, native)
        try:
            with failing_as_roomkit():
                remote_id = await native.connect(options)
            if self._current(session) is not call:
                raise RuntimeError("Voice session closed during connection")
            session.provider_session_id = remote_id
            session.state = VoiceSessionState.ACTIVE
            call.receiver = self._session_task(self._receive(call), name=f"realtime:{session.id}")
        except BaseException:
            if self._current(session) is call:
                await self.disconnect(session)
            raise

    async def _receive(self, call: _Call) -> None:
        session = call.session
        try:
            while self._current(session) is call:
                notification = await call.native.next()
                if self._current(session) is not call:
                    return
                if notification is None:
                    break
                event, pcm = notification
                kind, *args = json.loads(event)
                if kind == "error":
                    code, message, ended = args
                    if ended:
                        await self.disconnect(session)
                    await self._fire(self._error_callbacks, session, code, message, label="error")
                elif kind == "usage":
                    self._usage(session, args[0])
                elif kind == "delegation":
                    await self._fire(self._delegation_callbacks, session, *args, label=kind)
                elif kind == "tool":
                    cid, name, data, cut = args
                    if not self._book_tool_call(session, cid):
                        continue
                    notify = self._fire(
                        self._tool_call_callbacks,
                        session,
                        cid,
                        name,
                        CutArguments(data) if cut else data,
                        label="tool_call",
                    )
                    if self._concurrent_tools:
                        # A tool may need a later event on this same connection.
                        task = self._session_task(notify, name=f"tool:{session.id}")
                        call.tools.add(task)
                        task.add_done_callback(call.tools.discard)
                    else:
                        await notify
                elif kind == "cancelled":
                    await self._abandon_open_tool_calls(session, args[0])
                elif kind == "audio":
                    await self._fire(self._audio_callbacks, session, bytes(pcm), label="audio")
                elif kind == "transcription":
                    await self._fire(self._transcription_callbacks, session, *args, label=kind)
                else:
                    callbacks = {
                        "speech_start": self._speech_start_callbacks,
                        "speech_end": self._speech_end_callbacks,
                        "response_start": self._response_start_callbacks,
                        "response_end": self._response_end_callbacks,
                    }[kind]
                    if kind in ("response_start", "response_end"):
                        call.responding = kind == "response_start"
                    await self._fire(callbacks, session, label=kind)
        finally:
            if self._current(session) is call:
                await self.disconnect(session)
                await self._fire(
                    self._error_callbacks,
                    session,
                    "connection_closed",
                    "Realtime event stream closed",
                    label="error",
                )

    def _usage(self, session: VoiceSession, usage: dict[str, Any]) -> None:
        if self.full_duplex:
            # These counters cover the entire interaction, including earlier updates.
            if usage and usage != session.last_usage:
                session._last_usage = usage
                self._publish_usage(session)
        else:
            self._record_usage(
                session,
                usage.pop("input_tokens", 0),
                usage.pop("output_tokens", 0),
                details=usage,
            )

    async def send_event(self, session: VoiceSession, event: dict[str, Any]) -> None:
        if not self._raw_events:
            return await super().send_event(session, event)
        call = self._current(session)
        if call is None:
            raise RuntimeError("Realtime voice session is not connected")
        with failing_as_roomkit():
            await call.native.event(json.dumps(event, allow_nan=False))

    async def send_audio(self, session: VoiceSession, audio: bytes) -> None:
        if call := self._current(session):
            with failing_as_roomkit():
                await call.native.audio(audio)

    async def send_activity_start(self, session: VoiceSession) -> None:
        if call := self._current(session):
            with failing_as_roomkit():
                await call.native.activity_start()

    async def send_activity_end(self, session: VoiceSession) -> None:
        if call := self._current(session):
            with failing_as_roomkit():
                await call.native.activity_end()

    async def inject_text(
        self, session: VoiceSession, text: str, *, role: str = "user", silent: bool = False
    ) -> VoiceInjectionResult:
        if call := self._current(session):
            with failing_as_roomkit():
                result = await call.native.text(text, role, silent)
            return VoiceInjectionResult.model_validate_json(result)
        return VoiceInjectionResult(status="not_sent", reason="voice_not_connected", retryable=True)

    async def inject_image(
        self,
        session: VoiceSession,
        image_data: bytes,
        mime_type: str = "image/png",
        *,
        prompt: str = "",
        silent: bool = False,
    ) -> None:
        call = self._current(session)
        if call is None:
            raise RuntimeError("Voice session is not connected")
        with failing_as_roomkit():
            await call.native.image(image_data, mime_type, prompt, silent)

    async def submit_delegation_output(
        self, session: VoiceSession, delegation_id: str, text: str, *, spoken: bool
    ) -> None:
        if not self.supports_integrator_delegation:
            raise NotImplementedError(f"{self.name} does not accept delegation outputs")
        if call := self._current(session):
            with failing_as_roomkit():
                await call.native.delegation_output(delegation_id, text, spoken)

    @property
    def supports_tool_result_images(self) -> bool:
        return self._images

    async def submit_tool_parts(
        self, session: VoiceSession, call_id: str, parts: list[AITextPart | AIImagePart]
    ) -> None:
        if not self._images:
            return await super().submit_tool_parts(session, call_id, parts)
        if call := self._current(session):
            answerable, _ = self._answerable_tool_call(session, call_id)
            if answerable:
                payload = json.dumps([part.model_dump(mode="json") for part in parts])
                with failing_as_roomkit():
                    await call.native.parts(call_id, payload)

    async def submit_tool_result(self, session: VoiceSession, call_id: str, result: str) -> None:
        await self._submit(session, call_id, result, is_error=False)

    async def submit_tool_error(self, session: VoiceSession, call_id: str, result: str) -> None:
        await self._submit(session, call_id, result, is_error=True)

    async def _submit(
        self, session: VoiceSession, call_id: str, result: str, *, is_error: bool
    ) -> None:
        if call := self._current(session):
            answerable, _ = self._answerable_tool_call(session, call_id)
            if not answerable:
                return
            with failing_as_roomkit():
                rejected = await call.native.result(call_id, result, is_error)
            if rejected is not None:
                message, cancelled = rejected
                if self._current(session) is call:
                    await self._abandon_open_tool_calls(session, cancelled)
                raise ProviderError(message, provider=self.name)

    async def truncate_audio(self, session: VoiceSession, audio_end_ms: int) -> None:
        if call := self._current(session):
            with failing_as_roomkit():
                await call.native.truncate(max(0, audio_end_ms))

    async def interrupt(self, session: VoiceSession) -> None:
        if self.full_duplex:
            return
        if call := self._current(session):
            with failing_as_roomkit():
                await call.native.interrupt()

    async def reconfigure(
        self,
        session: VoiceSession,
        *,
        system_prompt: str | None = None,
        voice: str | None = None,
        tools: list[dict[str, Any]] | None = None,
        temperature: float | None = None,
        provider_config: dict[str, Any] | None = None,
    ) -> None:
        call = self._current(session)
        if call is None:
            raise RuntimeError("Voice session is not connected")
        with failing_as_roomkit():
            await call.native.reconfigure(
                json.dumps(
                    dict(
                        system_prompt=system_prompt,
                        voice=voice,
                        tools=tools,
                        temperature=temperature,
                        provider_config=provider_config,
                    ),
                    allow_nan=False,
                )
            )

    async def disconnect(self, session: VoiceSession) -> None:
        call = self._current(session)
        if call is None:
            return
        del self._calls[session.id]
        drained = asyncio.Event()
        self._draining[drained] = {asyncio.current_task(), call.receiver, *call.tools}
        try:
            await self._finish_call(call)
        finally:
            drained.set()
            del self._draining[drained]

    async def _finish_call(self, call: _Call) -> None:
        session = call.session
        abandoned = self._take_tool_calls(session)
        tools = [task for task in call.tools if task is not asyncio.current_task()]
        for tool in tools:
            tool.cancel()
        session.state = VoiceSessionState.ENDED
        task = call.receiver
        if task and task is not asyncio.current_task():
            task.cancel()
        try:
            with failing_as_roomkit():
                usage, finals = await call.native.disconnect()
            for event in finals:
                _, text, role, final = json.loads(event)
                await self._fire(
                    self._transcription_callbacks, session, text, role, final, label="transcription"
                )
            if usage:
                self._usage(session, json.loads(usage))
        finally:
            if task and task is not asyncio.current_task():
                with suppress(asyncio.CancelledError):
                    await task
            if tools:
                await asyncio.gather(*tools, return_exceptions=True)
            await self._abandon_tool_calls(session, list(abandoned))

    async def close(self) -> None:
        for call in list(self._calls.values()):
            await self.disconnect(call.session)
        # Another task may have detached a session and still be notifying tools.
        if not any(asyncio.current_task() in tasks for tasks in self._draining.values()):
            for drained in list(self._draining):
                await drained.wait()


class SymmetricPCMProvider[C: Config](Provider[C]):
    """Sessions that use a 16 kHz default for both the input and output."""

    async def connect(
        self,
        session: VoiceSession,
        *,
        system_prompt: str | None = None,
        voice: str | None = None,
        tools: list[dict[str, Any]] | None = None,
        temperature: float | None = None,
        input_sample_rate: int = 16000,
        output_sample_rate: int = 16000,
        server_vad: bool = True,
        provider_config: dict[str, Any] | None = None,
    ) -> None:
        """Use 16 kHz PCM in both directions."""
        await super().connect(
            session,
            system_prompt=system_prompt,
            voice=voice,
            tools=tools,
            temperature=temperature,
            input_sample_rate=input_sample_rate,
            output_sample_rate=output_sample_rate,
            server_vad=server_vad,
            provider_config=provider_config,
        )


class InteractiveProvider[C: Config](Provider[C]):
    """Realtime sessions that accept application state and user interface events."""

    async def set_state(self, session: VoiceSession, name: str, content: str | None) -> None:
        """Replace a named piece of application state, or clear it with None."""
        await self.reconfigure(
            session, provider_config={"state": {"name": name, "content": content}}
        )

    async def user_event(self, session: VoiceSession, content: str) -> None:
        """Inform the model of a click or other user-initiated action."""
        await self.reconfigure(session, provider_config={"user_event": content})


class DirectProvider[C: Config](Provider[C]):
    """Negotiate a caller-owned WebRTC peer without opening a managed room."""

    async def negotiate_webrtc(
        self,
        offer: realtime.WebRTCOffer,
        *,
        system_prompt: str | None = None,
        voice: str | None = None,
        provider_config: dict[str, Any] | None = None,
    ) -> realtime.WebRTCAnswer:
        """Exchange SDP after the application authorizes the caller and media."""
        if not hasattr(realtime, "WebRTCOffer"):
            raise ImportError("Direct WebRTC requires roomkit>=0.126.0")
        if not isinstance(offer, realtime.WebRTCOffer):
            raise TypeError("expected a WebRTCOffer")
        options = json.dumps(
            dict(
                system_prompt=system_prompt,
                voice=voice,
                tools=None,
                temperature=None,
                input_sample_rate=24000,
                output_sample_rate=24000,
                server_vad=True,
                provider_config=provider_config,
            ),
            allow_nan=False,
        )
        _process.start()
        with failing_as_roomkit():
            session_id, sdp = await self._factory.negotiate(offer.sdp, offer.video, options)
        return offer.accept(session_id, sdp)
