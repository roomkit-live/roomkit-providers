"""Capture generated access units and raw pixel expectations with RoomKit Python."""

from __future__ import annotations

import json
from fractions import Fraction
from importlib.metadata import version

from capture_pins import REPOSITORY, pins_header, roomkit_source

PINS_FILE = "scripts/video_capture_requirements.txt"
OUTPUT = REPOSITORY / "crates/roomkit-providers-ffmpeg/tests/fixtures/python_video.json"


def h264() -> list[str]:
    from roomkit.video._annexb import access_unit
    from roomkit.video.pipeline.encoder.pyav import PyAVVideoEncoder
    from roomkit.video.video_frame import VideoFrame

    encoder = PyAVVideoEncoder()
    packets = []
    try:
        for index in range(3):
            frame = VideoFrame(
                data=bytes([192 + index, 32, 12]) * (128 * 96),
                width=128,
                height=96,
                codec="raw_rgb24",
            )
            # The supplemental payload contains a build description and is not needed.
            units = [nal for nal in encoder.encode(frame) if nal[0] & 31 != 6]
            assert any(nal[0] & 31 == (5 if index == 0 else 1) for nal in units)
            packets.append(access_unit(units).hex())
        assert not encoder.flush()
        return packets
    finally:
        encoder.close()


def keyframe(codec: str) -> str:
    import av
    import numpy as np

    ctx = av.CodecContext.create(codec, "w")
    ctx.width, ctx.height = 128, 96
    ctx.pix_fmt = "yuv420p"
    ctx.time_base = Fraction(1, 30)
    ctx.thread_count = 1
    if codec == "libsvtav1":
        ctx.options = {"preset": "10", "svtav1-params": "lp=1"}
    data = np.full((96, 128, 3), (192, 32, 12), dtype=np.uint8)
    frame = av.VideoFrame.from_ndarray(data, format="rgb24").reformat(format="yuv420p")
    frame.pts = 0
    (packet,) = ctx.encode(frame) + ctx.encode(None)
    assert packet.is_keyframe
    return bytes(packet).hex()


def resized(codec: str) -> dict[str, int | str]:
    from roomkit.video.pipeline.resizer.pyav import PyAVVideoResizer
    from roomkit.video.video_frame import VideoFrame

    area = 68 * 36
    if codec == "raw_yuv420p":
        data = bytes([80]) * area + bytes([90]) * (area // 4) + bytes([180]) * (area // 4)
    elif codec == "raw_nv12":
        data = bytes([80]) * area + bytes([90, 180]) * (area // 4)
    else:
        data = bytes([80, 90, 180]) * area
    frame = VideoFrame(data=data, codec=codec, width=68, height=36)
    result = PyAVVideoResizer(width=34, height=18).resize(frame)
    return {
        "codec": result.codec,
        "width": result.width,
        "height": result.height,
        "size": len(result.data),
    }


def main() -> None:
    header = pins_header(PINS_FILE)
    revision, dirty = roomkit_source()
    if not revision or dirty:
        raise SystemExit("Install RoomKit from a clean, committed source checkout.")
    result = dict(
        header,
        roomkit_commit=revision,
        roomkit_version=version("roomkit"),
        h264=h264(),
        vp8=keyframe("libvpx"),
        vp9=keyframe("libvpx-vp9"),
        av1=keyframe("libsvtav1"),
        resized=[resized(fmt) for fmt in ("raw_rgb24", "raw_bgr24", "raw_yuv420p", "raw_nv12")],
    )
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_text(json.dumps(result, sort_keys=True, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
