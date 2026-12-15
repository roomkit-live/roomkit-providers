"""Listen for private texts or send one approved message from a linked test account."""

import argparse
import asyncio
import re
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

from roomkit.models import InboundMessage, InboundResult, TextContent
from roomkit.sources import EmitCallback, SourceStatus
from roomkit_providers.whatsapp.personal import WhatsAppDevice, WhatsAppPersonalSourceProvider


@asynccontextmanager
async def connected(
    device: WhatsAppDevice, receive: EmitCallback
) -> AsyncIterator[tuple[WhatsAppPersonalSourceProvider, asyncio.Task[None]]]:
    source = WhatsAppPersonalSourceProvider(device, live_only=True)
    listener = asyncio.create_task(source.start(receive))
    try:
        async with asyncio.timeout(60):
            while source.status != SourceStatus.CONNECTED:
                if listener.done():
                    await listener
                    raise RuntimeError("WhatsApp stopped before connecting.")
                await asyncio.sleep(0.05)
        yield source, listener
    finally:
        await source.stop()
        await listener


async def listen(device: WhatsAppDevice, *, show_text: bool = False) -> None:
    """Receive without a room, an agent or an outbound message."""

    async def receive(message: InboundMessage) -> InboundResult:
        if isinstance(message.content, TextContent):
            body = message.content.body
            detail = repr(body) if show_text else f"{len(body)} characters"
            print(f"Private text received ({detail})", flush=True)
        return InboundResult()

    async with connected(device, receive) as (_, listener):
        print("Listening for private texts. Press Ctrl+C to stop.", flush=True)
        await listener


async def exchange(device: WhatsAppDevice, recipient: str, body: str) -> None:
    reply: asyncio.Future[str] = asyncio.get_running_loop().create_future()
    accepted = False

    async def receive(message: InboundMessage) -> InboundResult:
        if (
            accepted
            and message.sender_id == recipient
            and not message.metadata["is_group"]
            and isinstance(message.content, TextContent)
            and not reply.done()
        ):
            reply.set_result(message.content.body)
        return InboundResult()

    async with connected(device, receive) as (source, listener):
        result = await source.send_text(recipient, body)
        if not result.success:
            print(f"Send result {result.error}. Check WhatsApp before trying again.")
            return
        accepted = True
        print(f"Server result {result.metadata['status']}. Waiting up to two minutes.")
        waiting: list[asyncio.Future[Any]] = [listener, reply]
        done, _ = await asyncio.wait(waiting, timeout=120, return_when=asyncio.FIRST_COMPLETED)
        if reply in done:
            print(f"Received {reply.result()!r}")
        else:
            print("No new private text matched the approved number.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Directory of an existing linked test device")
    parser.add_argument("--listen", action="store_true", help="Receive live private texts only")
    parser.add_argument("--show-text", action="store_true", help="Display texts with --listen")
    args = parser.parse_args()
    if args.show_text and not args.listen:
        parser.error("--show-text requires --listen")
    device = WhatsAppDevice(args.directory)
    if not device.label:
        raise SystemExit("Link a test device first.")
    try:
        if args.listen:
            asyncio.run(listen(device, show_text=args.show_text))
        else:
            send_once(device)
    except KeyboardInterrupt:
        print("Stopped.")
    except TimeoutError:
        raise SystemExit("WhatsApp timed out. Check the linked device.") from None
    except RuntimeError as exc:
        raise SystemExit(str(exc)) from None


def send_once(device: WhatsAppDevice) -> None:
    recipient = input("Consenting test recipient (+ and international number) > ").strip()
    if not re.fullmatch(r"\+[1-9][0-9]{1,14}", recipient):
        raise SystemExit("Expected an international phone number.")
    body = input("Text > ")
    if not body.strip():
        raise SystemExit("Empty message.")
    print(f"{device.label} → {recipient}\n{body!r}")
    if input("Type SEND to send this one message > ") != "SEND":
        print("Cancelled.")
        return
    asyncio.run(exchange(device, recipient, body))


if __name__ == "__main__":
    main()
