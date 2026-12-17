"""Convert between linked-device messages and RoomKit content."""

from roomkit.models import InboundMessage, RichContent, TextContent

from ..._native import _WhatsAppIncomingText as IncomingText


def inbound(channel_id: str, message: IncomingText) -> InboundMessage:
    button = message.button_reply
    context = {}
    if message.is_group:
        context = {
            "mentioned_jids": message.mentioned_jids,
            "mentions_self": message.mentions_self,
            "quoted_message_id": message.quoted_message_id,
            "quoted_sender_jid": message.quoted_sender_jid,
            "is_reply_to_assistant": message.is_reply_to_assistant,
        }
        if message.media_kind:
            context["group_media"] = message.media_kind
    elif kind := getattr(message, "media_kind", None):
        context["private_media"] = kind
    return InboundMessage(
        channel_id=channel_id,
        sender_id=message.sender_id,
        external_id=message.message_id,
        provider_message_id=message.message_id,
        idempotency_key=f"{message.chat_jid}:{message.raw_jid}:{message.message_id}",
        content=TextContent(body=message.body),
        metadata={
            "raw_jid": message.raw_jid,
            "chat_jid": message.chat_jid,
            "chat_id": message.chat_jid.partition("@")[0],
            "group_jid": message.chat_jid if message.is_group else "",
            "is_from_me": message.is_from_me,
            "is_group": message.is_group,
            "is_offline": message.is_offline,
            **context,
            **({"poll_id": message.poll_id} if message.poll_id else {}),
            **({"button_message_id": button[0], "callback_data": button[1]} if button else {}),
            "push_name": message.push_name,
            "timestamp": str(message.timestamp),
        },
    )


def buttons(content: RichContent) -> list[tuple[str, str, str]]:
    """Read RoomKit quick replies, Telegram-style links and postbacks."""
    buttons: list[tuple[str, str, str]] = []
    for button in content.buttons:
        label = button.get("text", button.get("label"))
        if "url" in button:
            if (
                button.get("type", "url") != "url"
                or {"callback_data", "payload", "id"} & button.keys()
            ):
                raise ValueError("Ambiguous link button")
            kind, data = "url", button["url"]
        elif button.get("type", "postback") == "postback":
            kind = "reply"
            data = button.get("callback_data", button.get("payload", button.get("id")))
        else:
            raise ValueError("Unsupported button")
        if not isinstance(label, str) or not isinstance(data, str):
            raise ValueError("Missing button label or action")
        buttons.append((label, kind, data))
    buttons.extend((text, "reply", text) for text in content.quick_replies)
    return buttons
