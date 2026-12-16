"""List groups, listen for texts, check typing or send an approved private message."""

import argparse
import asyncio
import re
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any

from roomkit.models import InboundMessage, InboundResult, RichContent, TextContent
from roomkit.sources import EmitCallback, SourceStatus
from roomkit_providers.whatsapp.personal import WhatsAppDevice, WhatsAppPersonalSourceProvider


@asynccontextmanager
async def connected(
    device: WhatsAppDevice, receive: EmitCallback, *, self_chat: bool, groups: bool = False
) -> AsyncIterator[tuple[WhatsAppPersonalSourceProvider, asyncio.Task[None]]]:
    source = WhatsAppPersonalSourceProvider(
        device, live_only=True, self_chat=self_chat, groups=groups
    )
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


async def listen(
    device: WhatsAppDevice,
    *,
    show_text: bool = False,
    self_only: bool = False,
    group: str | None = None,
) -> None:
    """Receive without a room, an agent or an outbound message."""

    async def receive(message: InboundMessage) -> InboundResult:
        meta = message.metadata
        if group is not None:
            if not meta["is_group"] or meta["group_jid"] != group:
                return InboundResult()
            label = "Group text"
            if meta["mentions_self"]:
                label += " (mentioned)"
            if meta["quoted_message_id"]:
                label += " (quoted reply)"
        else:
            if meta["is_group"] or (self_only and not meta["is_from_me"]):
                return InboundResult()
            label = "Note to self" if meta["is_from_me"] else "Private text"
        if isinstance(message.content, TextContent):
            body = message.content.body
            detail = repr(body) if show_text else f"{len(body)} characters"
            print(f"{label} received ({detail})", flush=True)
        return InboundResult()

    async with connected(device, receive, self_chat=group is None, groups=group is not None) as (
        _,
        listener,
    ):
        scope = "notes to yourself only" if self_only else "private texts and notes to yourself"
        if group is not None:
            scope = "texts in the selected group"
        print(f"Listening for {scope}. Press Ctrl+C to stop.", flush=True)
        await listener


async def check_typing(device: WhatsAppDevice, recipient: str, *, markers: bool = False) -> None:
    """Check typing in one chat, optionally between two approved text messages."""

    async def ignore(_: InboundMessage) -> InboundResult:
        return InboundResult()

    own = recipient == f"+{device.account}"
    async with connected(device, ignore, self_chat=own) as (source, _):

        async def marker(body: str) -> bool:
            receipt = await source.send_text(recipient, body)
            if not receipt.success:
                print(
                    f"{body} unconfirmed ({receipt.error}). Check WhatsApp before retrying.",
                    flush=True,
                )
                return False
            print(f"{body} server result: {receipt.metadata['status']}", flush=True)
            return True

        if markers and not await marker("START"):
            return

        clock = asyncio.get_running_loop().time
        start = clock()

        async def signal(active: bool) -> str:
            result = await source.send_typing(recipient, is_typing=active)
            state = "composing" if active else "paused"
            route = source.last_typing_route or "unknown"
            print(
                f"+{clock() - start:.3f}s {state} local write: {result} route={route}", flush=True
            )
            return result

        try:
            for _ in range(3):
                if await signal(True) != "sent":
                    break
                await asyncio.sleep(4)
        finally:
            await signal(False)
        if markers:
            await marker("END")


async def exchange(
    device: WhatsAppDevice, recipient: str, body: str, *, buttons: bool = False
) -> None:
    reply: asyncio.Future[str] = asyncio.get_running_loop().create_future()
    self_chat = recipient == f"+{device.account}"
    sent_id = None

    async def receive(message: InboundMessage) -> InboundResult:
        if (
            sent_id
            and message.provider_message_id != sent_id
            and message.metadata["is_from_me"] == self_chat
            and message.sender_id == recipient
            and not message.metadata["is_group"]
            and (not buttons or message.metadata.get("button_message_id") == sent_id)
            and isinstance(message.content, TextContent)
            and not reply.done()
        ):
            reply.set_result(message.content.body)
        return InboundResult()

    async with connected(device, receive, self_chat=self_chat) as (source, listener):
        if buttons:
            result = await source.send_rich(
                recipient, RichContent(body=body, quick_replies=["Montréal", "Québec", "Ottawa"])
            )
        else:
            result = await source.send_text(recipient, body)
        if not result.success:
            print(f"Send result {result.error}. Check WhatsApp before trying again.")
            return
        sent_id = result.provider_message_id
        print(f"Server result {result.metadata['status']}. Waiting up to two minutes.")
        if buttons:
            print("Tap a button in Message yourself on your phone.", flush=True)
        elif self_chat:
            print("Write a new note in Message yourself on your phone.")
        waiting: list[asyncio.Future[Any]] = [listener, reply]
        done, _ = await asyncio.wait(waiting, timeout=120, return_when=asyncio.FIRST_COMPLETED)
        if reply in done:
            print(f"Received {reply.result()!r}")
        elif buttons:
            print("No matching button tap received. Server acceptance does not confirm display.")
        else:
            print("No new private text matched the approved number.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Directory of an existing linked test device")
    parser.add_argument("--listen", action="store_true", help="Receive live texts without sending")
    parser.add_argument(
        "--list-groups", action="store_true", help="Display private group names, sizes and JIDs"
    )
    parser.add_argument(
        "--group", action="store_true", help="With --listen, prompt for one group JID"
    )
    parser.add_argument(
        "--self-chat",
        action="store_true",
        help="Listen only to notes to yourself or send to yourself",
    )
    parser.add_argument("--show-text", action="store_true", help="Display texts with --listen")
    parser.add_argument(
        "--typing-test",
        action="store_true",
        help="Check typing for 12 seconds, optionally between START and END messages",
    )
    parser.add_argument(
        "--buttons", action="store_true", help="Test reply buttons with --self-chat"
    )
    args = parser.parse_args()
    if args.list_groups and (args.listen or args.self_chat or args.typing_test or args.buttons):
        parser.error("--list-groups must be used on its own")
    if args.group and (not args.listen or args.self_chat):
        parser.error("--group requires --listen without --self-chat")
    if args.typing_test and (args.listen or args.buttons):
        parser.error("--typing-test cannot be combined with --listen or --buttons")
    if args.show_text and not args.listen:
        parser.error("--show-text requires --listen")
    if args.buttons and (args.listen or not args.self_chat):
        parser.error("--buttons requires --self-chat without --listen")
    device = WhatsAppDevice(args.directory)
    if not device.label:
        raise SystemExit("Link a test device first.")
    try:
        if args.list_groups:
            groups = asyncio.run(device.list_groups())
            print(f"{len(groups)} groups")
            for entry in groups:
                kind = "Community" if entry.is_community else "Group"
                size = entry.size if entry.size is not None else "?"
                print(f"{kind} {entry.name!r} ({size} members) {entry.jid}")
        elif args.listen:
            group = None
            if args.group:
                group = input("Test group JID from --list-groups > ").strip()
                if not re.fullmatch(r"[0-9]+(?:-[0-9]+)?@g\.us", group):
                    raise SystemExit("Expected a WhatsApp group JID.")
            asyncio.run(
                listen(device, show_text=args.show_text, self_only=args.self_chat, group=group)
            )
        else:
            send_once(
                device, self_chat=args.self_chat, buttons=args.buttons, typing_test=args.typing_test
            )
    except KeyboardInterrupt:
        print("Stopped.")
    except TimeoutError:
        raise SystemExit("WhatsApp timed out. Check the linked device.") from None
    except RuntimeError as exc:
        raise SystemExit(str(exc)) from None


def send_once(
    device: WhatsAppDevice,
    *,
    self_chat: bool = False,
    buttons: bool = False,
    typing_test: bool = False,
) -> None:
    recipient = (
        f"+{device.account}"
        if self_chat
        else input("Consenting test recipient (+ and international number) > ").strip()
    )
    if not re.fullmatch(r"\+[1-9][0-9]{1,14}", recipient):
        raise SystemExit("Expected an international phone number.")
    target = "Message yourself" if recipient == f"+{device.account}" else recipient
    if typing_test:
        print(f"{device.label} → {target}. Watch the chat for 12 seconds.")
        mode = input("Enter SEND for START and END messages, or TYPE for typing only > ")
        if mode in {"SEND", "TYPE"}:
            asyncio.run(check_typing(device, recipient, markers=mode == "SEND"))
        else:
            print("Cancelled.")
        return
    body = "Which city?" if buttons else input("Text > ")
    if not body.strip():
        raise SystemExit("Empty message.")
    print(f"{device.label} → {target}\n{body!r}")
    if buttons:
        print("[ Montréal ]  [ Québec ]  [ Ottawa ]")
    if input("Type SEND to send this one message > ") != "SEND":
        print("Cancelled.")
        return
    asyncio.run(exchange(device, recipient, body, buttons=buttons))


if __name__ == "__main__":
    main()
