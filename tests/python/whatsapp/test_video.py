"""An A/V call with a scripted phone, the real RoomKit channel and local codecs."""

import asyncio
import os
from collections import deque
from dataclasses import replace
from unittest.mock import Mock, call

import pytest
from roomkit import AudioVideoChannel, HookTrigger, RoomKit
from roomkit.video.backends.av import AudioVideoBackend
from roomkit.video.base import VideoChunk, VideoSessionState
from roomkit.video.video_frame import VideoFrame
from roomkit.voice import VoiceSessionState
from roomkit_providers.whatsapp.personal import WhatsAppVideoBackend, WhatsAppVoiceBackend
from roomkit_providers.whatsapp.personal import device as storage
from test_voice import ARGS, PCM, Peer
from text_peer import LID, PHONE, until

IDR = b"\x00\x00\x00\x01\x65\x88"
DELTA = b"\x00\x00\x01\x41\x00"
ANSWER = dict(caller=LID, room_id="room", channel_id="phone")


class CameraPeer(Peer):
    def __init__(self):
        super().__init__()
        self.state = "answered"
        self.video = deque()
        self.write_video = Mock(return_value=True)
        self.request_video_keyframe = Mock()
        self.take_video_keyframe_request = Mock(return_value=False)
        self.dial_video = Mock(side_effect=self.dial)

    def read_video(self):
        return self.video.popleft() if self.video else None


@pytest.fixture
async def camera(linked):
    device, source = linked
    device._text = source
    peer = CameraPeer()
    source.read_call_event = Mock(return_value=None)
    source.read_av_call = Mock(return_value=(42, LID, True))
    source.answer_video_call = Mock(return_value=peer)
    source.answer_call = Mock(return_value=peer)
    source.open_line.return_value = peer
    line = WhatsAppVideoBackend(device)
    try:
        yield line, source, peer
    finally:
        await line.close()


async def test_incoming_video_shares_one_call_and_hangup(camera):
    line, source, peer = camera
    assert isinstance(line, AudioVideoBackend)
    ready, started, ended, disconnected = Mock(), Mock(), Mock(), Mock()
    line.on_session_ready(ready)
    line.video.on_session_ready(started)
    line.video.on_client_disconnected(ended)
    line.on_call_disconnected(disconnected)
    assert line.poll_incoming() == LID and line.incoming_video
    session = await line.answer(**ANSWER)
    assert not line.incoming_video
    source.answer_video_call.assert_called_once_with(42)
    source.answer_call.assert_not_called()
    source.open_line.assert_not_called()
    video = line.video.get_session(session.id)
    assert video.state == VideoSessionState.ACTIVE
    assert video.participant_id == session.participant_id
    assert session.metadata["has_video"]
    ready.assert_called_once_with(session)
    started.assert_called_once_with(video)
    peer.state = "ended"
    await until(lambda: disconnected.called)
    assert session.state == VoiceSessionState.ENDED
    assert video.state == VideoSessionState.ENDED
    assert line.video.get_session(session.id) is None
    await line.video.send_video(video, IDR)
    peer.write_video.assert_not_called()
    await line.close()
    ended.assert_called_once_with(video)
    assert peer.finished and not source.finished


async def test_expired_or_unauthorized_offer_cannot_open_video(camera):
    line, source, _ = camera
    assert line.poll_incoming() == LID
    with pytest.raises(RuntimeError, match="matching"):
        await line.answer(**{**ANSWER, "caller": PHONE})
    assert not line.incoming_video
    assert line.poll_incoming() == LID
    source.read_av_call.return_value = None
    assert line.poll_incoming() is None and not line.incoming_video
    with pytest.raises(RuntimeError, match="matching"):
        await line.answer(**ANSWER)
    source.answer_video_call.assert_not_called()


async def test_audio_offer_on_av_line_stays_audio(camera):
    line, source, _ = camera
    source.read_av_call.return_value = (43, LID, False)
    assert line.poll_incoming() == LID and not line.incoming_video
    session = await line.answer(**ANSWER)
    source.answer_call.assert_called_once_with(43)
    source.answer_video_call.assert_not_called()
    assert line.video.get_session(session.id) is None


@pytest.mark.parametrize("video", [False, True])
async def test_only_explicit_video_dial_attaches_a_camera(camera, video):
    line, _, peer = camera
    peer.state = "ready"
    await line.start()
    session = await line.dial(**ARGS, video=video)
    assert peer.numbers == [PHONE]
    assert peer.dial_video.called == video
    assert (line.video.get_session(session.id) is not None) == video


async def test_voice_only_line_never_signals_a_video_dial(linked):
    device, _ = linked
    line = WhatsAppVoiceBackend(device)
    with pytest.raises(ValueError, match="WhatsAppVideoBackend"):
        await line.dial(**ARGS, video=True)
    storage.Session.assert_not_called()


async def test_local_video_disconnect_and_stale_sends(camera):
    line, _, peer = camera
    line.poll_incoming()
    audio = await line.answer(**ANSWER)
    video = line.video.get_session(audio.id)
    unknown = replace(video)
    line.video.send_video_sync(unknown, VideoFrame(IDR))
    line.video.request_keyframe(unknown)
    await line.video.disconnect(unknown)
    peer.write_video.assert_not_called()
    peer.request_video_keyframe.assert_not_called()
    assert not peer.finished
    with pytest.raises(ValueError, match="H.264"):
        line.video.send_video_sync(video, VideoFrame(IDR, codec="vp8"))
    with pytest.raises(ValueError, match="orientation"):
        line.video.send_video_sync(video, VideoFrame(IDR, metadata={"orientation": 4}))

    async def frames():
        yield VideoChunk(b"\x65\x88", timestamp_ms=100)
        yield VideoChunk(DELTA, timestamp_ms=200, is_final=True)
        raise AssertionError("consumed past final frame")

    await line.video.send_video(video, frames())
    assert peer.write_video.call_args_list == [call(IDR, 9000, 0), call(DELTA, 18000, 0)]
    peer.write_video.return_value = False
    await line.video.send_video(video, IDR)
    assert line.video.dropped_frames == 1
    await line.video.disconnect(video)
    assert peer.finished and audio.state == VoiceSessionState.ENDED
    assert line.video.list_sessions("room") == []


async def test_bridge_callbacks_keyframe_and_pcm_share_a_line(camera):
    line, _, peer = camera
    seen = []
    line.video.on_video_received(line.video.send_video_sync)
    line.video.add_video_tap(lambda session, frame: seen.append(frame))
    line.video.on_keyframe_requested(line.video.request_keyframe)
    peer.take_video_keyframe_request.side_effect = lambda: not peer.request_video_keyframe.called
    audio = Mock()
    line.on_audio_received(audio)
    line.poll_incoming()
    session = await line.answer(**ANSWER)
    peer.rx.append(PCM)
    peer.video.extend([(IDR, True, 1, 0xFFFFFFFF), (DELTA, False, 3, 2)])
    await line.send_audio(session, PCM)
    await until(lambda: len(seen) == 2 and peer.frames)
    assert audio.call_args.args[1].data == PCM
    assert peer.frames == [PCM]
    assert [f.sequence for f in seen] == [0, 1]
    assert [f.keyframe for f in seen] == [True, False]
    assert seen[0].metadata == {"orientation": 1, "rtp_timestamp": 0xFFFFFFFF}
    assert peer.write_video.call_args_list == [call(IDR, 0xFFFFFFFF, 1), call(DELTA, 2, 3)]
    peer.request_video_keyframe.assert_called_once_with()


async def test_roomkit_av_channel_taps_and_lifecycle(camera):
    line, _, peer = camera
    kit = RoomKit()
    av = AudioVideoChannel("phone", backend=line)
    frames = []
    av.add_video_media_tap(lambda session, frame: frames.append(frame))
    kit.register_channel(av)
    room = await kit.create_room()
    await kit.attach_channel(room.id, "phone")
    started, ended = asyncio.Event(), asyncio.Event()

    @kit.hook(HookTrigger.ON_VIDEO_SESSION_STARTED)
    async def starting(event, ctx):
        started.set()

    @kit.hook(HookTrigger.ON_VIDEO_SESSION_ENDED)
    async def ending(event, ctx):
        ended.set()

    try:
        line.poll_incoming()
        session = await line.answer(**{**ANSWER, "room_id": room.id})
        await kit.join(room.id, "phone", session=session)
        await until(started.is_set)
        peer.video.append((IDR, True, 0, 0))
        await until(lambda: frames)
        assert frames[0].data == IDR
        peer.state = "ended"
        await until(ended.is_set)
    finally:
        await kit.close()


async def test_h264_echo_decodes_after_roundtrip(camera):
    av = pytest.importorskip("av")
    import numpy as np
    from roomkit.video.pipeline.encoder.pyav import PyAVVideoEncoder

    line, _, peer = camera
    line.video.on_video_received(line.video.send_video_sync)
    line.poll_incoming()
    await line.answer(**ANSWER)
    encoder = PyAVVideoEncoder(320, 240, 15)
    decoder = av.CodecContext.create("h264", "r")
    pixels = np.full((240, 320, 3), (80, 20, 190), dtype=np.uint8)
    try:
        for i in range(3):
            nals = encoder.encode(VideoFrame(pixels.tobytes(), "raw_rgb24", 320, 240))
            au = b"".join(b"\x00\x00\x00\x01" + nal for nal in nals)
            peer.video.append((au, any(nal[0] & 31 == 5 for nal in nals), 0, i * 6000))
        await until(lambda: peer.write_video.call_count == 3)
        for sent in peer.write_video.call_args_list:
            (frame,) = decoder.decode(av.Packet(sent.args[0]))
            assert np.abs(frame.to_ndarray(format="rgb24").astype(float) - pixels).mean() < 5
    finally:
        encoder.close()


async def test_native_video_methods_fail_closed_outside_call(tmp_path):
    native = storage.Session(tmp_path, "15550002222")
    try:
        await until(lambda: native.finished)
        assert native.read_video() is None
        assert not native.write_video(IDR, 0, 0)
        assert not native.take_video_keyframe_request()
        native.request_video_keyframe()
        with pytest.raises(RuntimeError):
            native.read_av_call()
        with pytest.raises(RuntimeError):
            native.answer_video_call(123)
        with pytest.raises(RuntimeError):
            native.dial_video(PHONE)
    finally:
        native.close()


async def test_echo_example_only_answers_approved_video(linked, monkeypatch, capsys):
    import runpy
    from pathlib import Path

    examples = (
        Path(os.environ.get("ROOMKIT_EXAMPLES_DIR", Path(__file__).parents[4] / "roomkit-examples"))
        / "python/messaging/whatsapp"
    )
    monkeypatch.syspath_prepend(str(examples))
    echo = runpy.run_path(str(examples / "whatsapp_video_echo.py"))["echo"]
    device, source = linked
    peer = CameraPeer()
    source.read_call_event = Mock(return_value=None)
    source.read_av_call = Mock(side_effect=[(1, PHONE, True), (2, LID, False), (3, LID, True)])
    source.answer_video_call = Mock(return_value=peer)
    peer.video.extend([(IDR, True, 3, 9000), (DELTA, False, 0, 15000), (DELTA, False, 1, 21000)])

    def reflect(*_):
        if not peer.video:
            peer.state = "ended"
        return True

    peer.write_video.side_effect = reflect
    async with asyncio.timeout(4):
        await echo(device, LID)
    source.answer_video_call.assert_called_once_with(3)
    assert peer.write_video.call_args_list == [
        call(IDR, 9000, 3),
        call(DELTA, 15000, 0),
        call(DELTA, 21000, 1),
    ]
    assert peer.finished and source.finished
    output = capsys.readouterr().out
    assert PHONE not in output and LID not in output
    assert "1 IDR" in output
    assert [line for line in output.splitlines() if line.startswith("RTP rotation")] == [
        "RTP rotation: 3 (270° counterclockwise).",
        "RTP rotation: 0 (0° counterclockwise).",
        "RTP rotation: 1 (90° counterclockwise).",
    ]
