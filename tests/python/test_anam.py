"""WebRTC lifecycle through a local double of the optional Anam client."""

import asyncio
from contextlib import asynccontextmanager
from types import SimpleNamespace
from unittest import IsolatedAsyncioTestCase
from unittest.mock import AsyncMock, Mock, patch

import numpy as np
from roomkit.voice import VoiceSession
from roomkit_providers.anam import AnamConfig, AnamRealtimeProvider, realtime
from roomkit_providers.anam._convert import av_audio_to_pcm


class AnamTests(IsolatedAsyncioTestCase):
    def test_planar_and_interleaved_keep_the_same_channel(self):
        for data in ([[1, 2], [3, 4]], [[1, 3, 2, 4]]):
            frame = SimpleNamespace(
                layout=SimpleNamespace(channels=["left", "right"]),
                to_ndarray=lambda data=data: np.array(data, dtype=np.int16),
            )
            self.assertEqual(av_audio_to_pcm(frame, np), b"\x01\0\x02\0")

    async def test_sessions_keep_their_microphone_rates(self):
        clients = []
        closed = []

        async def frames():
            await asyncio.Future()
            yield

        @asynccontextmanager
        async def connect():
            client = SimpleNamespace(
                send_user_audio=Mock(), talk=AsyncMock(), audio_frames=frames, video_frames=frames
            )
            clients.append(client)
            try:
                yield client
            finally:
                closed.append(client)

        sdk = SimpleNamespace(
            PersonaConfig=SimpleNamespace,
            AnamClient=lambda **kw: SimpleNamespace(connect=connect),
        )
        config = AnamConfig(api_key="local-placeholder", persona_id="guide")
        self.assertNotIn("local-placeholder", repr(config))
        agent = AnamRealtimeProvider(config)
        a, b = (VoiceSession(name, "room", "caller", "voice") for name in ["a", "b"])
        with patch.object(realtime, "_anam_mod", sdk):
            try:
                await agent.connect(a, input_sample_rate=16000)
                await agent.connect(b, input_sample_rate=24000)
                await agent.send_audio(a, bytes(320))
                await agent.send_audio(b, bytes(480))
                clients[0].send_user_audio.assert_called_once_with(bytes(320), 16000, 1)
                clients[1].send_user_audio.assert_called_once_with(bytes(480), 24000, 1)
                await agent.inject_text(a, "Hello", role="assistant")
                clients[0].talk.assert_awaited_once_with("Hello")
                clients[1].talk.assert_not_awaited()
            finally:
                await agent.close()
        self.assertCountEqual(closed, clients)

    async def test_sdk_interrupt_and_transcripts_belong_to_one_connection(self):
        # Event names stand in for the Anam SDK's public enum.
        events = SimpleNamespace(
            USER_SPEECH_STARTED="start",
            USER_SPEECH_ENDED="end",
            MESSAGE_STREAM_EVENT_RECEIVED="partial",
            MESSAGE_RECEIVED="complete",
        )
        handlers = {}

        async def frames():
            await asyncio.Future()
            yield

        stream = SimpleNamespace(interrupt=AsyncMock(), audio_frames=frames, video_frames=frames)

        @asynccontextmanager
        async def connect():
            yield stream

        client = SimpleNamespace(
            connect=connect,
            add_listener=handlers.__setitem__,
            remove_listener=lambda event, listener: handlers.pop(event),
        )
        sdk = SimpleNamespace(
            AnamEvent=events, PersonaConfig=SimpleNamespace, AnamClient=lambda **kw: client
        )
        session = VoiceSession("call", "room", "caller", "voice")
        heard = []
        provider = AnamRealtimeProvider(AnamConfig(api_key="local-placeholder"))
        provider.on_transcription(lambda _, *args: heard.append(args))
        provider.on_speech_start(lambda _: heard.append("start"))
        provider.on_speech_end(lambda _: heard.append("end"))
        with patch.object(realtime, "_anam_mod", sdk):
            await provider.connect(session)
            await provider.interrupt(session)
            stream.interrupt.assert_awaited_once()
            await handlers["start"]("turn")
            user = SimpleNamespace(value="user")
            await handlers["partial"](
                SimpleNamespace(role=user, content="How", end_of_speech=False)
            )
            await handlers["partial"](SimpleNamespace(role=user, content="?", end_of_speech=True))
            final = handlers["complete"]
            await final(SimpleNamespace(role=user, content="How are you?"))
            await handlers["end"]("turn")
            await provider.disconnect(session)
            self.assertFalse(handlers)
            await provider.connect(VoiceSession("call", "other", "caller", "voice"))
            await final(SimpleNamespace(role=user, content="late"))
            await provider.close()
        self.assertEqual(
            heard, ["start", ("How", "user", False), ("How are you?", "user", True), "end"]
        )
