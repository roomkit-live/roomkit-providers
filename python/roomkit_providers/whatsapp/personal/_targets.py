"""Validate the original chat, sender and message ID for a quote, reaction or download."""

from roomkit.models import InboundMessage, TextContent

Target = tuple[str, str, str]


def group(
    message: InboundMessage, channel_id: str, *, own_group_messages: bool, account: str | None
) -> Target | None:
    metadata = message.metadata
    group = metadata.get("group_jid")
    sender = metadata.get("raw_jid")
    mid = message.provider_message_id
    if (
        message.channel_id != channel_id
        or metadata.get("is_group") is not True
        or (
            metadata.get("is_from_me") is not False
            and not (
                own_group_messages
                and metadata.get("is_from_me") is True
                and message.sender_id == f"+{account}"
            )
        )
        or not isinstance(group, str)
        or not group
        or group != metadata.get("chat_jid")
        or not isinstance(sender, str)
        or not sender
        or not mid
        or not isinstance(message.content, TextContent)
    ):
        return None
    return group, sender, mid


def incoming(message: InboundMessage, channel_id: str) -> Target | None:
    """Routing of any message from someone else. The native session checks it was read."""
    metadata = message.metadata
    chat, sender = metadata.get("chat_jid"), metadata.get("raw_jid")
    mid = message.provider_message_id
    if (
        message.channel_id != channel_id
        or metadata.get("is_from_me") is not False
        or not isinstance(chat, str)
        or not isinstance(sender, str)
        or not mid
    ):
        return None
    return chat, sender, mid


def private(message: InboundMessage, channel_id: str) -> Target | None:
    metadata = message.metadata
    chat, sender = metadata.get("chat_jid"), metadata.get("raw_jid")
    mid = message.provider_message_id
    if (
        message.channel_id != channel_id
        or metadata.get("is_offline") is not False
        or any(key in metadata for key in ("poll_id", "button_message_id", "callback_data"))
        or metadata.get("is_group") is not False
        or metadata.get("is_from_me") is not False
        or metadata.get("group_jid") != ""
        or "group_media" in metadata
        or not isinstance(chat, str)
        or not chat.endswith(("@lid", "@s.whatsapp.net"))
        or not isinstance(sender, str)
        or not sender.endswith(("@lid", "@s.whatsapp.net"))
        or not mid
        or not isinstance(message.content, TextContent)
    ):
        return None
    return chat, sender, mid
