# iMessage with Chert and RoomKit

Use `IMessageChannel` to attach an Apple Messages conversation to a RoomKit
room. The channel owns routing. The provider talks to Chert. To change
providers, supply another `IMessageProvider` when you create the channel.

This guide uses the RoomKit Python checkout that adds
[RFC Appendix A.19](https://github.com/roomkit-live/roomkit-specs/blob/main/roomkit-rfc.md#a19-imessage-channel).
The examples cover one-to-one text. FaceTime has a separate audio transport.

## Try a reply offline

Run the following script in an environment with that checkout installed.
It uses the public mock and needs no key or network access.

```python
import asyncio

from roomkit import IMessageChannel, InboundMessage, RoomKit, TextContent
from roomkit.providers.imessage import MockIMessageProvider


async def main():
    kit = RoomKit()
    provider = MockIMessageProvider()
    kit.register_channel(IMessageChannel("apple", provider=provider))
    try:
        incoming = InboundMessage(
            channel_id="apple",
            sender_id="alex@example.org",
            metadata={"chat_id": "chat-42"},
            idempotency_key="event-1",
            content=TextContent(body="Is anyone there?"),
        )
        result = await kit.process_inbound(incoming)
        assert result.event is not None
        assert result.event.source.participant_id == "alex@example.org"
        await kit.post(result.event.room_id, "Hello Alex!")
        assert [sent["to"] for sent in provider.sent] == ["chat-42"]
        assert (await kit.process_inbound(incoming)).duplicate
    finally:
        await kit.close()


asyncio.run(main())
```

`sender_id` identifies the author. The inbound `chat_id` becomes the binding's
`imessage_chat_id`. A reply always targets that chat. To attach an existing
chat, pass `metadata={"imessage_chat_id": chat_id}` to `kit.attach_channel`.

## Choose the Python implementation

Use the reference providers in `roomkit.providers.imessage` for a
Python-only application. To use the Rust client, build this checkout of
`roomkit-providers` using the [installation guide](../python.md#installation)
and keep the matching RoomKit Python checkout installed.

```python
from roomkit import IMessageChannel
from roomkit_providers.imessage.chert import chert_provider


def apple_channel(config):
    return IMessageChannel("apple", provider=chert_provider(config))
```

Pass a `ChertConfig` or `ChertSharedConfig` from RoomKit. The factory returns
a provider that accepts and returns RoomKit's Python models.
The [Rust client](../../crates/roomkit-providers-chert/README.md) handles
all Chert requests, including replies, Shared inbox polling, the Dedicated
event stream, conversation creation and status queries. It also verifies and
parses Dedicated webhooks. To use it in the examples below, replace either
provider constructor with `chert_provider` and keep its configuration.

The native client raises RoomKit's `ProviderError` on a failed inbox, stream
or status read. Invalid webhooks raise `ValueError`. Check `ProviderResult.success`
after a send. Always close the provider or its owning RoomKit instance to
stop pending stream reads.

## Choose the API for the line

| | Trial or Shared | Dedicated |
| --- | --- | --- |
| Python provider | `ChertSharedIMessageProvider` | `ChertIMessageProvider` |
| Authentication | Project API key and project ID | Tenant slug and signing secret |
| API host | `app.chert.dev` | `console.chert.dev` |
| Inbound text | Poll `inbox()` | Signed webhook or authenticated event stream |
| Reply address | Configured contact ID on this line | Chert chat ID |

Keep credentials in a secret file or secret manager. Use the existing Chert
project. A project key cannot authenticate the Dedicated API.

## Receive on a trial or Shared line

Complete [Chert onboarding](https://app.chert.dev/skills.md) on the existing
project. The trial requires the verification message to come from the
phone number over iMessage. SMS and an Apple Account email do not qualify.
During a trial, reply only within 24 hours of an inbound text from the
verified phone.

The following example reads one window without sending anything. Define
`CHERT_PROJECT_ID`, `CHERT_LINE_ID` and `CHERT_VERIFIED_PHONE` privately.
For this example the project API key is in `~/.secrets/chert`.

```python
import asyncio
import os
from pathlib import Path

from roomkit.providers.imessage import ChertSharedConfig, ChertSharedIMessageProvider


async def read_window():
    provider = ChertSharedIMessageProvider(ChertSharedConfig(
        project_id=os.environ["CHERT_PROJECT_ID"],
        line_id=os.environ["CHERT_LINE_ID"],
        api_key=Path("~/.secrets/chert").expanduser().read_text().strip(),
        contacts={"tester": os.environ["CHERT_VERIFIED_PHONE"]},
    ))
    try:
        window = await provider.inbox(channel_id="apple")
        print(len(window), "matching inbound texts")
    finally:
        await provider.close()


asyncio.run(read_window())
```

Use a separate provider per line. List **every verified phone** on that line
in `contacts` using E.164 numbers. Chert exposes only the last four digits.
Unknown suffixes are ignored and duplicate suffixes in the roster are
rejected. A match cannot authenticate the sender for a sensitive action.

The API returns the latest 50 project messages in a rolling window.
`inbox()` filters by line and returns matching inbound texts oldest first.
To avoid replying to history, remember the IDs from your first poll.
Pass new messages to `kit.process_inbound` and persist handled IDs across
restarts. Busy projects can miss messages between polls.

## Receive on a Dedicated line

Supply the API signing secret for sends and a separate subscription secret
for webhook verification. In a web application, register the channel once
and call `kit.close()` at application shutdown.

```python
import os

from roomkit import IMessageChannel, RoomKit
from roomkit.providers.imessage import ChertConfig, ChertIMessageProvider

kit = RoomKit()
provider = ChertIMessageProvider(ChertConfig(
    tenant=os.environ["CHERT_TENANT"],
    signing_secret=os.environ["CHERT_SIGNING_SECRET"],
    webhook_secret=os.environ["CHERT_WEBHOOK_SECRET"],
))
kit.register_channel(IMessageChannel("apple", provider=provider))


async def receive(raw_body: bytes, signature: str) -> int:
    try:
        message = provider.webhook(raw_body, signature, channel_id="apple")
    except ValueError:
        return 400
    if message is not None:
        result = await kit.process_inbound(message)
        if result.error:
            return 500
    return 204
```

Pass the original request bytes and `X-Webhook-Signature` to `receive`.
The provider checks the signature and a five-minute timestamp window before
parsing. It skips groups, receipts, outbound echoes and media-only messages.
For development without a public webhook, consume
`provider.events(channel_id="apple")` with `async for`. It resumes on a
server TTL close. Handle unexpected disconnects in your application.

Use `await provider.send_to_handle(event, handle)` only to initiate an
authorized conversation. For an existing chat, reply through its room.
A queued send can be reconciled with `await provider.message_status(message_id)`.
Check the result's `metadata` for the reported status and service. Acceptance
does not confirm delivery. Reconcile uncertain outcomes before any resend.

See Chert's [send API](https://docs.chert.dev/api/sending),
[inbound webhooks](https://docs.chert.dev/api/receiving-replies) and
[event stream](https://docs.chert.dev/api/events).

## Try the local AI demo

Follow the [demo setup](../../examples/chert/README.md) first. From the
repository root, `./examples/chert/run --messages` uses a local model and a
mock iMessage conversation. The demo checks that a duplicate input
produces only one reply. The explicit `--reply-live` option sends real
messages on a private trial.

Run `./examples/chert/run` for the separate local microphone demo.
RoomKit handles speech detection, transcription, the AI turn and speech
synthesis. This command does not answer FaceTime. Chert lists
[direct WebSocket audio](https://docs.chert.dev/facetime/capabilities)
as experimental and subject to per-line enablement.
