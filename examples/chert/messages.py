"""Talk to the local RoomKit AI by text. External replies require --reply-live."""

from __future__ import annotations

import argparse
import asyncio
import os
from pathlib import Path

from agent import PROMPT, local_model
from roomkit import AIChannel, IMessageChannel, InboundMessage, RoomKit, TextContent
from roomkit.providers.imessage import (
    ChertSharedConfig,
    ChertSharedIMessageProvider,
    IMessageProvider,
    MockIMessageProvider,
)


def shared_line() -> ChertSharedIMessageProvider:
    """For a private trial with one verified tester, no other joined phones."""
    from roomkit_providers.imessage.chert import chert_provider

    secret = Path(os.getenv("CHERT_KEY_FILE", "~/.secrets/chert")).expanduser()
    return chert_provider(
        ChertSharedConfig(
            project_id=os.environ["CHERT_PROJECT_ID"],
            line_id=os.environ["CHERT_LINE_ID"],
            api_key=secret.read_text().strip(),
            contacts={"tester": os.environ["CHERT_VERIFIED_PHONE"]},
        )
    )


async def run(provider: IMessageProvider, question: str) -> None:
    kit = RoomKit()
    llm = local_model()
    kit.register_channel(IMessageChannel("line", provider=provider))
    kit.register_channel(AIChannel("ai", provider=llm, system_prompt=PROMPT, max_tokens=100))
    try:
        room = await kit.create_room()
        await kit.attach_channel(room.id, "line", metadata={"imessage_chat_id": "tester"})
        await kit.attach_channel(room.id, "ai")
        await llm.start()
        if isinstance(provider, MockIMessageProvider):
            message = InboundMessage(
                channel_id="line",
                sender_id="tester",
                metadata={"chat_id": "tester"},
                content=TextContent(body=question),
                idempotency_key="local-question",
            )
            await kit.process_inbound(message, room_id=room.id)
            duplicate = await kit.process_inbound(message, room_id=room.id)
            if (
                not duplicate.duplicate
                or len(provider.sent) != 1
                or provider.sent[0]["to"] != "tester"
            ):
                raise RuntimeError("Expected exactly one reply to the tester")
            print("Vous >", question)
            print("RoomKit >", provider.sent[0]["event"].content.body)
            return
        if not isinstance(provider, ChertSharedIMessageProvider):
            raise TypeError("Expected the trial or mock provider")
        # Skip the entire initial window, including any verification messages.
        seen = {msg.external_id for msg in await provider.inbox(channel_id="line")}
        print("Waiting for new inbound texts. Live replies enabled. Ctrl+C to stop.", flush=True)
        while True:
            await asyncio.sleep(5)
            for msg in await provider.inbox(channel_id="line"):
                if msg.external_id in seen:
                    continue
                seen.add(msg.external_id)
                result = await kit.process_inbound(msg, room_id=room.id)
                if result.error or any(
                    d.status == "failed" for d in result.delivery_results.values()
                ):
                    raise RuntimeError("Check the message state in Chert before retrying.")
    finally:
        await kit.close()
        await llm.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--reply-live", action="store_true", help="Send real iMessage replies")
    mode.add_argument("--text", default="Quelle est la capitale de la France ?")
    args = parser.parse_args()
    try:
        asyncio.run(run(shared_line() if args.reply_live else MockIMessageProvider(), args.text))
    except KeyboardInterrupt:
        pass
