"""Answer one approved WhatsApp video call and return the caller's H.264 pictures.

Use a dedicated test account. Run with --pair once to link it. A second phone
calls the linked account. The example never opens a local camera or microphone.
"""

import argparse
import asyncio
import re
import sys
import tempfile
import webbrowser
from pathlib import Path

from roomkit import AudioVideoChannel, RoomKit
from roomkit.models import InboundMessage, InboundResult
from roomkit.video.base import VideoSession
from roomkit.video.video_frame import VideoFrame
from roomkit_providers.whatsapp.personal import WhatsAppDevice, WhatsAppVideoBackend
from whatsapp_personal import connected


async def pair(device: WhatsAppDevice) -> None:
    """Open each short-lived QR locally, only on an explicit pairing request."""
    if device.account:
        print("This device is already linked.")
        return
    if device.directory.exists() and any(device.directory.iterdir()):
        raise RuntimeError("Choose an empty directory for a new link.")
    print("On the test account, open WhatsApp > Linked devices > Link a device.")
    with tempfile.TemporaryDirectory() as directory:
        pairing = device.pair()
        try:
            last = None
            async with asyncio.timeout(180):
                while True:
                    state = pairing.poll()
                    if state == "linked":
                        print("Device linked. Run again without --pair to accept a call.")
                        return
                    if state == "qr":
                        png = pairing.qr_png()
                        if png and png != last:
                            image = Path(directory) / "whatsapp.png"
                            image.write_bytes(png)
                            if not webbrowser.open(image.as_uri()):
                                print(f"Open {image} locally to scan the QR.")
                            last = png
                    elif state not in {"connecting", "saving"}:
                        raise RuntimeError(f"Pairing failed ({state}).")
                    await asyncio.sleep(0.25)
        finally:
            pairing.close()


async def approve(caller: str) -> bool:
    """Read one line on a private terminal while the source keeps running."""
    loop = asyncio.get_running_loop()
    ready = asyncio.Event()
    print(f"Video from {caller}. Type ANSWER within 19 seconds: ", end="", flush=True)
    loop.add_reader(sys.stdin, ready.set)
    try:
        async with asyncio.timeout(19):
            await ready.wait()
        return sys.stdin.readline().strip() == "ANSWER"
    except TimeoutError:
        raise RuntimeError("Offer expired. Run again and call back.") from None
    finally:
        loop.remove_reader(sys.stdin)


async def echo(device: WhatsAppDevice, approved: str | None) -> None:
    async def ignore(_: InboundMessage) -> InboundResult:
        return InboundResult()

    async with connected(device, ignore, self_chat=False) as (_, listener):
        line = WhatsAppVideoBackend(device)
        kit = RoomKit()
        channel = AudioVideoChannel("phone", backend=line)
        ended = asyncio.Event()
        frames = keys = 0
        last_rotation = None

        def reflect(video: VideoSession, frame: VideoFrame) -> None:
            nonlocal frames, keys, last_rotation
            frames += 1
            keys += int(frame.keyframe)
            line.video.send_video_sync(video, frame)
            rotation = frame.metadata["orientation"]
            if rotation != last_rotation:
                print(f"RTP rotation: {rotation} ({rotation * 90}° counterclockwise).")
                last_rotation = rotation
            if frames == 1 or frames % 100 == 0:
                print(f"Received {frames} frames, {keys} IDR, {line.video.dropped_frames} dropped.")

        channel.add_video_media_tap(reflect)
        line.video.on_keyframe_requested(line.video.request_keyframe)
        line.on_call_disconnected(lambda _: ended.set())
        try:
            kit.register_channel(channel)
            room = await kit.create_room()
            await kit.attach_channel(room.id, "phone")
            print("Waiting for one direct video call. Press Ctrl+C to stop.", flush=True)
            while not listener.done():
                caller = line.poll_incoming()
                if caller and line.incoming_video:
                    allowed = await approve(caller) if approved is None else caller == approved
                    if allowed:
                        break
                    print("Skipped an unapproved offer.")
                await asyncio.sleep(0.1)
            else:
                await listener
                return

            session = await line.answer(caller=caller, room_id=room.id, channel_id="phone")
            await kit.join(room.id, "phone", session=session)
            video = line.video.get_session(session.id)
            if video is None:
                raise RuntimeError("Call ended before the video track was ready.")
            line.video.request_keyframe(video)
            print("Connected. Check the remote tile on the calling phone. Audio is silent.")
            await ended.wait()
            print(f"Ended. {frames} frames, {keys} IDR, {line.video.dropped_frames} dropped.")
        finally:
            try:
                await line.close()
            finally:
                await kit.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Private linked-device directory")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--pair", action="store_true", help="Link a new test device and exit")
    group.add_argument("--caller", help="Only answer this exact E.164 number or WhatsApp @lid")
    args = parser.parse_args()
    device = WhatsAppDevice(args.directory.expanduser(), device_name="RoomKit Video")
    if not args.pair:
        if not device.account:
            parser.error("Link a dedicated test device with --pair first.")
        if args.caller is None and not (sys.stdin.isatty() and sys.stdout.isatty()):
            parser.error("Use a private interactive terminal or specify --caller.")
        if args.caller is not None and not re.fullmatch(
            r"\+[1-9][0-9]{1,14}|[0-9]+@lid", args.caller
        ):
            parser.error("Use an international number with + or an exact WhatsApp @lid.")
    try:
        asyncio.run(pair(device) if args.pair else echo(device, args.caller))
    except KeyboardInterrupt:
        pass
    except (RuntimeError, OSError, EOFError) as error:
        parser.exit(1, f"{error or 'WhatsApp timed out.'}\n")


if __name__ == "__main__":
    main()
