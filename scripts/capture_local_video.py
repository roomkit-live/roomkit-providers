"""Record the RoomKit Python webcam contract with a simulated capture device."""

import asyncio
import json
from importlib.metadata import version
from unittest.mock import MagicMock, patch

from capture_pins import REPOSITORY, pins_header, roomkit_source

# The base RoomKit imports need no extra distribution for this fake camera.
PINS_FILE = "scripts/http_capture_requirements.txt"
OUTPUT = REPOSITORY / "crates/roomkit-providers-local-video/tests/fixtures/python_webcam.json"


async def capture() -> dict[str, object]:
    from roomkit.video.backends.local import LocalVideoBackend

    cv = MagicMock()
    device = cv.VideoCapture.return_value
    device.get.return_value = 1
    device.read.return_value = (True, object())
    cv.cvtColor.return_value.tobytes.return_value = bytes([11, 22, 33])
    with patch("roomkit.video.backends.local._import_cv2", return_value=cv):
        camera = LocalVideoBackend()
    lost = asyncio.Queue()
    camera.on_client_disconnected(lost.put_nowait)
    frames = asyncio.Queue()
    ready = []
    camera.on_session_ready(lambda session: ready.append(session))
    camera.on_video_received(lambda session, frame: frames.put_nowait((session, frame)))
    session = await camera.connect("room", "alice", "camera", metadata={"label": "desk"})
    try:
        assert not cv.VideoCapture.called
        await camera.start_capture(session)
        await camera.start_capture(session)
        source, frame = await asyncio.wait_for(frames.get(), timeout=2)
        assert source is session
        ready_count = len(ready)
        _, last = await asyncio.wait_for(frames.get(), timeout=2)
        await camera.stop_capture(session)
        device.release.assert_called_once()
        while not frames.empty():
            _, last = frames.get_nowait()
        await camera.start_capture(session)
        _, resumed = await asyncio.wait_for(frames.get(), timeout=2)
        await camera.stop_capture(session)
        assert lost.empty()
        device.read.return_value = (False, None)
        await camera.start_capture(session)
        disconnected = await asyncio.wait_for(lost.get(), timeout=2)
        assert disconnected is session
        assert lost.empty()
        assert not camera.list_sessions("room")
        loss_state = camera.get_session(session.id).state.value
        await camera.disconnect(session)
        return {
            "metadata": session.metadata,
            "ready_count": ready_count,
            "resume": {
                "sequence_step": resumed.sequence - last.sequence,
                "timestamp_advanced": resumed.timestamp_ms > last.timestamp_ms,
                "keyframe": resumed.keyframe,
            },
            "read_failure": loss_state,
            "first_frame": {
                "data": list(frame.data),
                "codec": frame.codec,
                "width": frame.width,
                "height": frame.height,
                "sequence": frame.sequence,
                "keyframe": frame.keyframe,
            },
            "disconnected": camera.get_session(session.id).state.value,
        }
    finally:
        await camera.close()


def main() -> None:
    header = pins_header(PINS_FILE)
    revision, dirty = roomkit_source()
    if not revision or dirty:
        raise SystemExit("Install RoomKit from a clean, committed source checkout.")
    result = dict(
        header,
        roomkit_commit=revision,
        roomkit_version=version("roomkit"),
        webcam=asyncio.run(capture()),
    )
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_text(json.dumps(result, sort_keys=True, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
