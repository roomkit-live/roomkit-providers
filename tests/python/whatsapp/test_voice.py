"""Local PCM and lifecycle checks using the installed extension with a scripted peer."""

import asyncio
from collections import deque
from unittest.mock import Mock

import pytest
from roomkit.voice.base import AudioChunk, VoiceSessionState
from roomkit_providers.whatsapp.personal import WhatsAppDevice, WhatsAppVoiceBackend
from roomkit_providers.whatsapp.personal import device as storage

NUMBER = "+12025550123"
ARGS = dict(to_uri=NUMBER, room_id="room", channel_id="phone", timeout=1)
PCM = b"\x00\x20" * 960


class Peer:
    def __init__(self):
        self.state = "ready"
        self.finished = False
        self.frames = []
        self.rx = deque()
        self.numbers = []

    def dial(self, number):
        self.numbers.append(number)
        self.state = "answered"

    def write(self, pcm):
        assert len(pcm) == 1920
        if any(pcm):
            self.frames.append(pcm)
        return True

    def read(self):
        return self.rx.popleft() if self.rx else None

    def close(self):
        self.finished = True


def test_pair_link_requires_flush_and_private_storage(monkeypatch, tmp_path):
    directory = tmp_path / "device"
    session = Mock(state="qr", qr="synthetic", finished=False)
    monkeypatch.setattr(storage, "Session", Mock(return_value=session))
    device = WhatsAppDevice(directory, device_name="RoomKit Assistant")
    assert device.label is None
    pairing = device.pair()
    storage.Session.assert_called_once_with(directory, device_name="RoomKit Assistant")
    (directory / "device.db").touch()
    assert directory.stat().st_mode & 0o077 == 0
    assert pairing.poll() == "qr"
    assert pairing.qr_png().startswith(b"\x89PNG")
    session.qr = None
    session.state, session.account = "ready", "15550002222"
    assert pairing.qr_png() is None
    assert pairing.poll() == "saving"
    session.close.assert_called_once()
    assert WhatsAppDevice(directory).label is None
    session.state, session.finished = "closed", True
    assert pairing.poll() == "linked"
    assert WhatsAppDevice(directory).label == "WhatsApp · ••••2222"
    (directory / "account").write_text("15550003333")
    with pytest.raises(RuntimeError):
        device.connect()
    assert storage.Session.call_count == 1


async def test_unlink_requires_a_confirmed_reset_and_does_not_follow_a_relink(
    monkeypatch, tmp_path
):
    marker = tmp_path / "account"
    marker.write_text("15550002222")
    (tmp_path / "device.db").touch()
    device = WhatsAppDevice(tmp_path)
    device._contacts = [("Example", NUMBER)]
    cached = WhatsAppDevice(tmp_path)
    cached._contacts = device._contacts
    assert cached.find_contacts("Example")
    session = Mock(state="failed", finished=True)
    factory = Mock(unlink=Mock(return_value=session))
    monkeypatch.setattr(storage, "Session", factory)
    with pytest.raises(RuntimeError, match="Could not unlink"):
        await device.unlink()
    factory.unlink.assert_called_once_with(
        tmp_path, "15550002222", device_name="RoomKit", local_only=False
    )
    assert marker.exists() and device.contacts_loaded
    session.close.assert_called_once()

    marker.write_text("15550003333")
    with pytest.raises(RuntimeError):
        await device.unlink(local_only=True)
    assert factory.unlink.call_count == 1
    marker.write_text("15550002222")
    session.state = "closed"
    await device.unlink()
    assert not marker.exists() and not device.contacts_loaded and device.label is None
    assert not cached.find_contacts("Example") and not cached.contacts_loaded
    with pytest.raises(RuntimeError):
        device.connect()


async def test_unlink_local_only_obeys_native_device_lock_and_preserves_other_files(tmp_path):
    fcntl = pytest.importorskip("fcntl")

    marker = tmp_path / "account"
    marker.write_text("15550002222")
    (tmp_path / "device.db").touch()
    other = tmp_path / "unrelated"
    other.write_text("keep")
    device = WhatsAppDevice(tmp_path)
    with (tmp_path / "session.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with pytest.raises(BlockingIOError):
            await device.unlink(local_only=True)
    assert marker.exists()
    # A blank store cannot authenticate a remote logout.
    with pytest.raises(RuntimeError):
        await device.unlink()
    assert marker.exists()
    await device.unlink(local_only=True)
    assert not marker.exists() and other.read_text() == "keep"
    assert WhatsAppDevice(tmp_path).account is None


async def test_unlink_refuses_running_source(tmp_path):
    device = WhatsAppDevice(tmp_path)
    assert not device.line_busy
    device._text = Mock(line_busy=True)
    assert device.line_busy
    with pytest.raises(BlockingIOError):
        await device.unlink(local_only=True)


def test_cancelled_pairing_never_records_device(monkeypatch, tmp_path):
    session = Mock(state="ready", account="15550002222")
    monkeypatch.setattr(storage, "Session", lambda *a, **kw: session)
    pairing = WhatsAppDevice(tmp_path).pair()
    pairing.close()
    assert pairing.poll() == "cancelled"
    session.close.assert_called_once()
    assert not (tmp_path / "account").exists()


@pytest.fixture
async def line():
    peer = Peer()
    device = Mock()
    device.connect.return_value = peer
    backend = WhatsAppVoiceBackend(device)
    await backend.start()
    try:
        yield backend, peer
    finally:
        await backend.close()
        assert peer.finished


async def test_bidirectional_pcm_and_remote_disconnect(line):
    backend, peer = line
    received, played = [], []
    ended = asyncio.Event()
    backend.on_audio_received(lambda _, frame: received.append(frame.data))
    backend.on_audio_played(lambda _, frame: played.append(frame.data))
    backend.on_call_disconnected(lambda _: ended.set())
    session = await backend.dial(**ARGS)
    assert session.metadata["transport_sample_rate"] == 16000
    peer.rx.append(PCM)
    await backend.send_audio(session, PCM[:642])
    await backend.send_audio(session, PCM[642:] + PCM[:80])
    await asyncio.wait_for(backend.wait_playback(session), 2)
    assert peer.frames == played == [PCM, PCM[:80].ljust(1920, b"\0")]
    assert b"".join(received) == PCM
    peer.state = "ended"
    await asyncio.wait_for(ended.wait(), 1)
    assert session.state == VoiceSessionState.ENDED
    assert backend.get_session(session.id) is None
    assert peer.numbers == [NUMBER]


async def test_unsubscribe_removes_only_its_own_registration(line):
    backend, peer = line
    callback = Mock()
    unsubscribe = backend.on_call_disconnected(callback)
    backend.on_call_disconnected(callback)
    unsubscribe()
    unsubscribe()
    ended = asyncio.Event()
    backend.on_call_disconnected(lambda _: ended.set())
    session = await backend.dial(**ARGS)
    peer.state = "ended"
    await asyncio.wait_for(ended.wait(), 1)
    callback.assert_called_once_with(session)


async def test_stream_resampling_and_interruption(line):
    backend, peer = line
    session = await backend.dial(**ARGS)
    await backend.send_audio(session, b"\xff" * 3000)
    await backend.cancel_audio(session)

    async def chunks():
        yield AudioChunk(b"\x00\x20" * 1440, sample_rate=24000, is_final=True)

    await asyncio.wait_for(backend.send_audio(session, chunks()), 2)
    assert peer.frames == [PCM]
    await backend.disconnect(session)
    assert peer.finished


async def test_no_answer_timeout_and_no_redial(line):
    backend, peer = line
    peer.dial = lambda number: setattr(peer, "state", "dialing")
    with pytest.raises(TimeoutError):
        await backend.dial(**{**ARGS, "timeout": 0.05})
    assert peer.finished
    with pytest.raises(RuntimeError):
        await backend.dial(**ARGS)


async def test_dial_cancelled_while_waiting_for_pickup(line):
    backend, peer = line
    peer.dial = Mock()
    task = asyncio.create_task(backend.dial(**ARGS))
    await asyncio.sleep(0)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert peer.finished
    peer.dial.assert_called_once_with(NUMBER)


async def test_refuse_extension_before_signaling(line):
    backend, peer = line
    with pytest.raises(ValueError):
        await backend.dial(**{**ARGS, "to_uri": "101"})
    assert not peer.numbers


def test_native_session_preserves_python_errors_before_starting_worker(tmp_path):
    missing = tmp_path / "missing"
    with pytest.raises(ValueError, match="Link WhatsApp"):
        storage.Session(missing, text_groups=False)
    with pytest.raises(FileNotFoundError):
        storage.Session(missing, "15550002222")
    assert not missing.exists()


async def test_native_missing_identity_fails_before_network(tmp_path):
    # Run the actual Python extension, SQLite store and SDK builder. An empty
    # database cannot belong to the selected account and must never start a bot.
    session = storage.Session(tmp_path, "15550002222")
    async with asyncio.timeout(5):
        while not session.finished:  # noqa: ASYNC110 - native thread
            assert session.qr is None
            await asyncio.sleep(0.02)
    assert session.state == "unlinked"
    assert session.failure == "unlinked"
    assert session.read() is None
    assert (tmp_path / "device.db").is_file()
    with pytest.raises(RuntimeError, match="WhatsApp not ready"):
        session.dial(NUMBER)
    with pytest.raises(ValueError, match="PCM16"):
        session.write(bytes(2))


async def test_access_revoked_during_reconnect():
    peer = Peer()
    device = Mock()
    device.connect.return_value = peer
    allowed = True
    backend = WhatsAppVoiceBackend(device, can_dial=lambda: allowed)
    await backend.start()
    allowed = False
    with pytest.raises(RuntimeError, match="access has ended"):
        await backend.dial(**ARGS)
    assert peer.finished and not peer.numbers


async def test_contact_snapshot_is_local_scoped_and_accent_insensitive(monkeypatch, tmp_path):
    peer = Mock(
        state="ready",
        finished=True,
        contacts=[
            ("Chloé Dupré", "+12025550123"),
            ("Chloe R.", "+12025550124"),
            ("Marie", "+12025550125"),
        ],
    )
    device = WhatsAppDevice(tmp_path)
    monkeypatch.setattr(device, "connect", Mock(return_value=peer))
    assert not device.find_contacts("Chloe")
    await device.load_contacts()
    await device.load_contacts()
    peer.load_contacts.assert_called_once()
    peer.dial.assert_not_called()
    peer.close.assert_called_once()
    assert device.find_contacts("Chloé") == peer.contacts[:2]
    assert device.find_contacts("dupre chloe") == peer.contacts[:1]
    assert not device.find_contacts("")
    assert not WhatsAppDevice(tmp_path).contacts_loaded
    device.clear_contacts()
    assert not device.contacts_loaded and not device.find_contacts("Chloe")
    await device.load_contacts()
    assert peer.load_contacts.call_count == 2


async def test_setup_failure_is_not_pickup_or_no_answer(line, caplog):
    backend, peer = line
    peer.failure = "lookup_failed"
    peer.dial = Mock(side_effect=lambda _: setattr(peer, "state", "failed"))
    with pytest.raises(RuntimeError, match="before media"):
        await backend.dial(**ARGS)
    assert backend.failure_reason == "lookup_failed"
    assert "stage=dial reason=lookup_failed" in caplog.text
    assert NUMBER not in caplog.text
    assert not backend.list_sessions("room")
    peer.dial.assert_called_once_with(NUMBER)
    assert peer.finished


async def test_setup_timeout_before_offer_is_not_no_answer(line):
    backend, peer = line
    peer.dial = Mock()
    with pytest.raises(RuntimeError, match="setup timed out"):
        await backend.dial(**{**ARGS, "timeout": 0.05})
    assert backend.failure_reason == "setup_timeout"
    peer.dial.assert_called_once_with(NUMBER)
    assert peer.finished


async def test_revoked_device_is_cleared_only_on_new_qr(monkeypatch, tmp_path):
    peer = Mock(state="locked", finished=False)
    monkeypatch.setattr(storage, "Session", lambda *a, **kw: peer)
    (tmp_path / "device.db").touch()
    marker = tmp_path / "account"
    marker.write_text("15550002222")
    device = WhatsAppDevice(tmp_path)
    pairing = device.pair()
    for state in ("locked", "replaced", "failed", "connecting"):
        peer.state = state
        assert pairing.poll() == state
        assert device.label and marker.exists()
    peer.state = "qr"
    assert pairing.poll() == "qr"
    assert device.label is None and not marker.exists()
    pairing.close()


@pytest.mark.parametrize(
    "delivery",
    [
        "acknowledged",
        "sent",
        "already_ended",
        "local_only",
        "partial",
        "timeout",
        "ack_timeout",
        "ack_error",
        "ack_unverified",
        "unverified_target",
    ],
)
async def test_hangup_records_signaling_outcome(line, caplog, delivery):
    backend, peer = line
    caplog.set_level("INFO")
    session = await backend.dial(**ARGS)

    def end():
        peer.finished = True
        peer.hangup_status = delivery

    peer.close = Mock(side_effect=end)
    await backend.disconnect(session)
    await backend.close()
    peer.close.assert_called_once()
    assert backend.hangup_status == delivery
    assert f"status={delivery}" in caplog.text
    unconfirmed = delivery not in {"acknowledged", "sent", "already_ended"}
    assert ("delivery unconfirmed" in caplog.text) is unconfirmed
    assert NUMBER not in caplog.text


def incoming(tmp_path):
    (tmp_path / "account").write_text("15550002222")
    (tmp_path / "device.db").touch()
    device = WhatsAppDevice(tmp_path)
    peer = Peer()
    peer.state = "answered"
    device._text = source = Mock(account=device.account)
    source.read_call.return_value = (123, "9876@lid")
    source.answer_call.return_value = peer
    return device, source, peer, WhatsAppVoiceBackend(device)


async def test_incoming_diagnostics_do_not_log_caller_or_provider_errors(tmp_path, caplog):
    _, source, _, line = incoming(tmp_path)
    caplog.set_level("INFO")
    source.read_call_event.side_effect = ["listening", "direct_joinable"]
    source.read_call.side_effect = [None, (123, "9876@lid")]
    assert line.poll_incoming() is None
    caller = line.poll_incoming()
    assert caller == "9876@lid"
    source.answer_call.side_effect = RuntimeError(f"private {NUMBER}")
    with pytest.raises(RuntimeError):
        await line.answer(caller=caller, room_id="owner", channel_id="phone")
    assert "event=listening" in caplog.text and "event=direct_joinable" in caplog.text
    assert "stage=answer reason=answer_failed" in caplog.text
    assert caller not in caplog.text and NUMBER not in caplog.text
    source.close.assert_not_called()


async def test_direct_offer_must_be_accepted_explicitly_on_its_own_link(tmp_path):
    device, source, peer, line = incoming(tmp_path)
    caller = line.poll_incoming()
    assert caller == "9876@lid"
    source.answer_call.assert_not_called()
    ended = asyncio.Event()
    line.on_call_disconnected(lambda session: ended.set())
    session = await line.answer(caller=caller, room_id="owner", channel_id="phone")
    source.answer_call.assert_called_once_with(123)
    assert not peer.numbers and session.participant_id == "whatsapp-caller"
    assert session.metadata["transport_sample_rate"] == 16000
    await line.send_audio(session, PCM)
    await asyncio.wait_for(line.wait_playback(session), 2)
    assert peer.frames == [PCM]
    peer.state = "ended"
    await asyncio.wait_for(ended.wait(), 2)
    await line.close()
    source.close.assert_not_called()
    assert device._text is source and peer.finished


@pytest.mark.parametrize("change", ["link", "caller", "expired", "restarted"])
async def test_cannot_answer_an_offer_after_change(tmp_path, change):
    device, source, peer, line = incoming(tmp_path)
    caller = line.poll_incoming()
    if change == "link":
        (tmp_path / "account").write_text("15550003333")
    elif change == "caller":
        caller = NUMBER
    elif change == "expired":
        source.read_call.return_value = None
        assert line.poll_incoming() is None
    else:
        device._text = Mock()
    with pytest.raises(RuntimeError):
        await line.answer(caller=caller, room_id="owner", channel_id="phone")
    source.answer_call.assert_not_called()
    await line.close()
    assert not peer.finished


async def test_cancel_while_answering_releases_only_the_line(tmp_path):
    device, source, peer, line = incoming(tmp_path)
    peer.state = "connecting"
    task = asyncio.create_task(
        line.answer(caller=line.poll_incoming(), room_id="owner", channel_id="phone")
    )
    await asyncio.sleep(0)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert peer.finished
    source.close.assert_not_called()
    assert device._text is source
