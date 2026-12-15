"""Send one approved text through a linked test account and wait for a private reply."""

import argparse
import asyncio
import re
from pathlib import Path
from typing import Any

from roomkit.models.delivery import InboundMessage, InboundResult
from roomkit.models.event import TextContent
from roomkit.sources.base import SourceStatus
from roomkit_providers_whatsapp_personal import WhatsAppDevice, WhatsAppPersonalSourceProvider


async def exchange(device: WhatsAppDevice, recipient: str, body: str) -> None:
    source = WhatsAppPersonalSourceProvider(device)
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

    listener = asyncio.create_task(source.start(receive))
    try:
        async with asyncio.timeout(60):
            while source.status != SourceStatus.CONNECTED:
                if listener.done():
                    return
                await asyncio.sleep(0.05)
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
    finally:
        await source.stop()
        await listener


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Directory of an existing linked test device")
    device = WhatsAppDevice(parser.parse_args().directory)
    if not device.label:
        raise SystemExit("Link a test device first.")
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
    try:
        asyncio.run(exchange(device, recipient, body))
    except TimeoutError:
        raise SystemExit("WhatsApp timed out. Check the linked device.") from None
    except RuntimeError as exc:
        raise SystemExit(str(exc)) from None


if __name__ == "__main__":
    main()
