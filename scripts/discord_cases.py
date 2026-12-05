"""The cases ``generate_discord_cases.py`` runs on RoomKit's Python Discord
provider, ``DiscordBotProvider``, each a call of the provider once its
``DiscordGatewaySource`` is connected to a fake of Discord
(``discord_fake.py``):

- ``send``: what it sends of a room's message, by its content (a text, an
  embed of a rich message, a media's URL in the text, a ``data:`` URI as a
  file, a composite part by part, a reply, a ``thread_id`` that is no
  Discord id and no reply), what
  it refuses before any request (an empty message, a source not connected,
  a recipient that is no Discord id, a ``data:`` URI that does not decode),
  the ``ValueError`` aiohttp raises of a file name holding a control
  character but a tab,
  where it finds the channel (the gateway's cache, else
  ``GET /channels/{id}``) and a channel that takes no message (a category,
  a forum, a media channel), what it gives of Discord's refusals, of
  discord.py's retries and waits, and of a request that got no answer, in
  the channel's lookup as in the send;
- ``send_reaction``: the message read, then the reaction put, and what it
  raises, an id that is no Discord id before any request.

A request names its method (``method``) and holds its arguments, as the
Telegram replay's ``Asked`` reads them. A case's configuration holds the
keyword arguments of ``DiscordConfig`` and, under ``gateway``, what the fake
gateway made known before the call.
"""

from __future__ import annotations

import base64
from typing import Any

from discord_objects import (
    BOT,
    CATEGORY,
    DIRECTORY,
    FORUM,
    GENERAL,
    GUILD,
    MEDIA,
    PERSON,
    SUPPORT,
    channel,
    dm_channel,
    message,
    user,
)
from sms_capture import composite, media, rich, text
from wire_capture import (
    KEY,
    LOST,
    REFUSED,
    RESET,
    TIMED_OUT,
    Case,
    Reply,
    annotate,
    answer,
    half,
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

CALL = "discord_call"

# What the gateway makes known: one guild, its category and two text
# channels in it.
KNOWN: dict[str, Any] = {
    "ready": True,
    "guilds": [
        {
            "id": GUILD,
            "name": "RoomKit",
            "channels": [
                {"id": CATEGORY, "type": 4, "name": "Text Channels"},
                {"id": GENERAL, "type": 0, "name": "general", "parent_id": CATEGORY},
                {"id": SUPPORT, "type": 0, "name": "support", "parent_id": CATEGORY},
            ],
        }
    ],
}
CONFIG: dict[str, Any] = {"bot_token": KEY, "gateway": KNOWN}
# The same guild, made known with channels that take no message beside
# its own: a forum, a media channel, and a directory, which discord.py
# does not keep.
EVERY_KIND: dict[str, Any] = {
    "ready": True,
    "guilds": [
        {
            **KNOWN["guilds"][0],
            "channels": [
                *KNOWN["guilds"][0]["channels"],
                {"id": FORUM, "type": 15, "name": "questions", "parent_id": CATEGORY},
                {"id": MEDIA, "type": 16, "name": "gallery", "parent_id": CATEGORY},
                {"id": DIRECTORY, "type": 14, "name": "directory", "parent_id": CATEGORY},
            ],
        }
    ],
}
EVERY_KIND_CONFIG: dict[str, Any] = {"bot_token": KEY, "gateway": EVERY_KIND}
# A source never started, and one whose gateway has not sent READY.
NOT_STARTED: dict[str, Any] = {"bot_token": KEY, "gateway": None}
NOT_READY: dict[str, Any] = {"bot_token": KEY, "gateway": {"ready": False, "guilds": []}}

# Channels the gateway did not make known: a text channel of the guild, a
# direct message channel.
UNCACHED = "1300000000000000150"
DM = "1300000000000000160"

# The message a send creates, and the one a reaction or a reply is to.
SENT = "1300000000000001001"
EARLIER = "1300000000000000900"
EMOJI = "1300000000000000700"

BOT_AUTHOR = user(BOT, "roomkit-bot", bot=True)
PERSON_AUTHOR = user(PERSON, "alice", "Alice")

PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
PDF = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n"


def data_uri(data: bytes, mime_type: str) -> str:
    return f"data:{mime_type};base64,{base64.b64encode(data).decode('ascii')}"


def send(
    content: dict[str, Any] | None = None, to: Any = GENERAL, thread_id: str | None = None
) -> dict[str, Any]:
    """A send of a room's message: its content, the channel, and the
    event's ``channel_data.thread_id``."""
    content = content if content is not None else text("Your order has shipped.")
    return {"method": "send", "content": content, "to": to, "thread_id": thread_id}


def reaction(
    emoji: str = "👍", channel_id: str = GENERAL, message_id: str = EARLIER
) -> dict[str, Any]:
    return {
        "method": "send_reaction",
        "channel_id": channel_id,
        "message_id": message_id,
        "emoji": emoji,
    }


def created(
    content: str = "Your order has shipped.",
    channel_id: str = GENERAL,
    message_id: str = SENT,
    **more: Any,
) -> Reply:
    """Discord's answer to a message it created: the message."""
    return answer(message(message_id, channel_id, BOT_AUTHOR, content, **more))


def refused(status: int, words: str, code: int, **more: Any) -> Reply:
    """Discord's JSON error."""
    return answer({"message": words, "code": code, **more}, status)


def found(data: dict[str, Any]) -> Reply:
    """Discord's answer to a read of an object it holds: the object."""
    return answer(data)


NO_CONTENT = Reply(status=204, headers={}, text="")
SERVER_ERROR = refused(500, "500: Internal Server Error", 0)
EARLIER_MESSAGE = found(message(EARLIER, GENERAL, PERSON_AUTHOR, "Can you confirm?"))

# -- A room's message, by its content ------------------------------------------------------

SENT_KIND = "send"
case("a_text", SENT_KIND, CALL, CONFIG, send(), created())
case(
    "a_text_beyond_ascii",
    SENT_KIND,
    CALL,
    CONFIG,
    send(text("Votre commande est partie ✓ 📦 **à bientôt**")),
    created("Votre commande est partie ✓ 📦 **à bientôt**"),
)
case(
    "a_system_message",
    SENT_KIND,
    CALL,
    CONFIG,
    send({"type": "system", "body": "The room was closed.", "code": "closed"}),
    created("The room was closed."),
)
case(
    "a_template_and_its_body",
    SENT_KIND,
    CALL,
    CONFIG,
    send({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    created("Your code is 1234."),
)
EMBED = {"type": "rich", "description": "**Pick one**"}
case(
    "a_rich_message",
    SENT_KIND,
    CALL,
    CONFIG,
    send(rich("**Pick one**")),
    created("", embeds=[EMBED]),
)
case(
    "a_rich_message_and_its_plain_text",
    SENT_KIND,
    CALL,
    CONFIG,
    send(rich("<b>Pick one</b>", format="html", plain_text="Pick one")),
    created("", embeds=[{**EMBED, "description": "Pick one"}]),
)
PICTURE = "https://cdn.example.com/p/0.jpg"
case("a_picture_by_its_url", SENT_KIND, CALL, CONFIG, send(media(PICTURE)), created(PICTURE))
case(
    "a_picture_by_its_url_and_its_caption",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(PICTURE, caption="Look")),
    created(f"Look\n{PICTURE}"),
)
# Discord takes 2000 characters of content, where the caption, a newline and
# the URL go: the caption is cut to what the URL leaves, by RFC 6.6's rule
# (ending with "...", without it below four characters), and left out where
# the URL leaves none.
CAPTION = "c" * 2000
case(
    "a_picture_and_a_caption_past_the_room_its_url_leaves",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(PICTURE, caption=CAPTION)),
    created(f"{CAPTION[:1965]}...\n{PICTURE}"),
)


def picture_url(length: int) -> str:
    """A picture's URL ``length`` characters long."""
    stem = "https://cdn.example.com/p/"
    return stem + "a" * (length - len(stem) - len(".jpg")) + ".jpg"


case(
    "a_picture_whose_url_leaves_three_characters_of_its_caption",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(picture_url(1996), caption="Look")),
    created(f"Loo\n{picture_url(1996)}"),
)
case(
    "a_picture_whose_url_leaves_no_room_for_its_caption",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(picture_url(1999), caption="Look")),
    created(picture_url(1999)),
)
case(
    "a_picture_by_a_url_of_2000_characters_and_its_caption",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(picture_url(2000), caption="Look")),
    created(picture_url(2000)),
)
# Characters are code points, not bytes: a URL of 1530 (3030 bytes) leaves
# 469 of the content, which a caption of 469 emoji (1876 bytes) fills whole.
WIDE_PICTURE = "https://cdn.example.com/p/" + "é" * 1500 + ".jpg"
WIDE_CAPTION = "\U0001f600" * 469
case(
    "a_picture_by_a_url_beyond_ascii_and_a_caption_of_emoji_that_fills_its_room",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(WIDE_PICTURE, caption=WIDE_CAPTION)),
    created(f"{WIDE_CAPTION}\n{WIDE_PICTURE}"),
)


def uploaded(filename: str, size: int, content: str = "", message_id: str = SENT) -> Reply:
    """Discord's answer to a message that carries one file."""
    url = f"https://cdn.discordapp.com/attachments/{GENERAL}/1300000000000002001/{filename}"
    file = {
        "id": "1300000000000002001",
        "filename": filename,
        "size": size,
        "url": url,
        "proxy_url": url.replace("cdn.discordapp.com", "media.discordapp.net"),
        "content_type": "application/octet-stream",
    }
    return created(content, message_id=message_id, attachments=[file])


case(
    "a_picture_as_a_data_uri",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png"), "image/png")),
    uploaded("attachment.png", len(PNG)),
)
case(
    "a_data_uri_and_its_caption",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png"), "image/png", caption="Look")),
    uploaded("attachment.png", len(PNG), "Look"),
)
case(
    "a_data_uri_and_its_filename",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PDF, "application/pdf"), "application/pdf", filename="receipt.pdf")),
    uploaded("receipt.pdf", len(PDF)),
)
# discord.py's File, given a name and no spoiler flag, as the provider
# gives it, takes every SPOILER_ the name opens with off and writes one back
# where there was any, in the message's attachments and its file part. A
# spoiler_ in another case is part of the name (RMK-2516).
for name, given, written in [
    ("a_data_uri_whose_filename_is_a_spoiler", "SPOILER_receipt.pdf", "SPOILER_receipt.pdf"),
    (
        "a_data_uri_whose_filename_repeats_the_spoiler_prefix",
        "SPOILER_SPOILER_receipt.pdf",
        "SPOILER_receipt.pdf",
    ),
    ("a_data_uri_whose_filename_is_only_spoiler_prefixes", "SPOILER_SPOILER_", "SPOILER_"),
    (
        "a_data_uri_whose_filename_holds_a_lowercase_spoiler",
        "spoiler_receipt.pdf",
        "spoiler_receipt.pdf",
    ),
]:
    case(
        name,
        SENT_KIND,
        CALL,
        CONFIG,
        send(media(data_uri(PDF, "application/pdf"), "application/pdf", filename=given)),
        uploaded(written, len(PDF)),
    )
# discord.py writes its form through aiohttp (quote_fields=False): a file
# name's quote is escaped with a backslash, a tab sent as is, and any other
# control character refused with a ValueError before any request (RMK-2443).
case(
    "a_data_uri_whose_filename_holds_a_quote",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PDF, "application/pdf"), "application/pdf", filename='a "b".pdf')),
    uploaded('a "b".pdf', len(PDF)),
)
case(
    "a_data_uri_whose_filename_holds_a_tab",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PDF, "application/pdf"), "application/pdf", filename="a\tb.pdf")),
    uploaded("a\tb.pdf", len(PDF)),
)
case(
    "a_data_uri_whose_filename_holds_a_delete",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PDF, "application/pdf"), "application/pdf", filename="a\x7fb.pdf")),
)
case(
    "a_data_uri_without_a_type",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media("data:;base64," + base64.b64encode(PDF).decode(), "application/pdf")),
    uploaded("attachment.pdf", len(PDF)),
)
# The file is named by the URI's own type, else the media's mime_type, else
# image/png, as parse_data_uri types its bytes (RMK-2419).
case(
    "a_data_uri_without_a_type_or_a_mime_type",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media("data:;base64," + base64.b64encode(PNG).decode(), "")),
    uploaded("attachment.png", len(PNG)),
)
case(
    "a_data_uri_whose_type_is_not_its_mime_type",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png"), "image/jpeg")),
    uploaded("attachment.png", len(PNG)),
)
case(
    "a_data_uri_and_a_caption_of_2000_characters",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png"), "image/png", caption=CAPTION)),
    uploaded("attachment.png", len(PNG), CAPTION),
)
UNDECODED = "data:image/png;base64,QUJDM"
case(
    "a_data_uri_that_does_not_decode",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(UNDECODED, "image/png", caption="Look")),
)
# A data: URI is read as every provider reads one (parse_data_uri): base64
# where the header's last parameter says so, in any case, its missing
# padding repaired; percent-encoded text otherwise (RFC 2397). A base64
# payload past repair is refused before any request.
case(
    "a_data_uri_of_percent_encoded_text",
    SENT_KIND,
    CALL,
    CONFIG,
    send(
        media(
            "data:text/plain;charset=utf-8,caf%C3%A9%20au%20lait",
            "text/plain",
            filename="note.txt",
        )
    ),
    uploaded("note.txt", len("café au lait".encode())),
)
case(
    "a_data_uri_of_text_that_reads_as_base64",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media("data:text/plain,abcd", "text/plain")),
    uploaded("attachment.plain", len(b"abcd")),
)
case(
    "a_data_uri_whose_marker_is_upper_case",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png").replace(";base64,", ";BASE64,"), "image/png")),
    uploaded("attachment.png", len(PNG)),
)
case(
    "a_data_uri_missing_its_padding",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png").rstrip("="), "image/png")),
    uploaded("attachment.png", len(PNG)),
)
for name, payload in {
    "a_data_uri_of_a_sign_outside_base64": "QUJD!!MTIz",
    "a_data_uri_padded_within": "QU=JD",
    "a_data_uri_of_no_payload": "",
}.items():
    case(
        name, SENT_KIND, CALL, CONFIG, send(media(f"data:image/png;base64,{payload}", "image/png"))
    )
case(
    "a_data_uri_sent_again_after_a_server_error",
    SENT_KIND,
    CALL,
    CONFIG,
    send(media(data_uri(PNG, "image/png"), "image/png")),
    SERVER_ERROR,
    uploaded("attachment.png", len(PNG)),
)
REFERENCE = {"type": 0, "channel_id": GENERAL, "message_id": EARLIER, "guild_id": GUILD}
case(
    "a_reply",
    SENT_KIND,
    CALL,
    CONFIG,
    send(text("Confirmed."), thread_id=EARLIER),
    created("Confirmed.", type=19, message_reference=REFERENCE),
)

# -- A composite, part by part ---------------------------------------------------------------

# Each part of a composite is a message of its own, sent as that part alone
# is, in order (RMK-2398): the result names the first message, a reply is the
# first message's, and a part Discord refuses ends the send.
COMPOSITE = "send composite"
SENT_NEXT = "1300000000000001002"
PICTURE_2 = "https://cdn.example.com/p/1.jpg"
case(
    "a_composite_of_a_text_and_a_picture",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(text("Here it is"), media(PICTURE))),
    created("Here it is"),
    created(PICTURE, message_id=SENT_NEXT),
)
case(
    "a_composite_of_two_pictures_and_a_caption",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(media(PICTURE), media(PICTURE_2, caption="the second"))),
    created(PICTURE),
    created(f"the second\n{PICTURE_2}", message_id=SENT_NEXT),
)
case(
    "a_composite_of_a_rich_message_and_a_data_uri",
    COMPOSITE,
    CALL,
    CONFIG,
    send(
        composite(
            rich("**Pick one**"), media(data_uri(PNG, "image/png"), "image/png", caption="Look")
        )
    ),
    created("", embeds=[EMBED]),
    uploaded("attachment.png", len(PNG), "Look", message_id=SENT_NEXT),
)
case(
    "a_composite_whose_caption_passes_the_room_its_url_leaves",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(text("Here it is"), media(PICTURE, caption=CAPTION))),
    created("Here it is"),
    created(f"{CAPTION[:1965]}...\n{PICTURE}", message_id=SENT_NEXT),
)
case(
    "a_composite_in_a_composite",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(composite(text("Hello"), text("")), media(PICTURE, caption="Look"))),
    created("Hello"),
    created(f"Look\n{PICTURE}", message_id=SENT_NEXT),
)
case(
    "a_composite_of_two_texts",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(text("Hello"), text("there"))),
    created("Hello"),
    created("there", message_id=SENT_NEXT),
)
case(
    "a_composite_reply",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(text("Confirmed."), media(PICTURE)), thread_id=EARLIER),
    created("Confirmed.", type=19, message_reference=REFERENCE),
    created(PICTURE, message_id=SENT_NEXT),
)
case(
    "a_composite_whose_second_part_is_refused",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(text("Here it is"), media(PICTURE), text("And more"))),
    created("Here it is"),
    refused(403, "Missing Permissions", 50013),
)
case(
    "a_composite_with_nothing_to_send",
    COMPOSITE,
    CALL,
    CONFIG,
    send(composite(text(""), {"type": "location", "latitude": 45.5, "longitude": -73.6})),
)

# A thread_id that is no Discord id (ASCII digits within 64 bits) answers
# no message: the message is sent on its own.
NO_REPLY = "send no reply"
NO_MESSAGE_ID = {
    "a_thread_id_of_letters": "abc",
    "a_thread_id_and_a_sign": "+5",
    "a_thread_id_and_a_space": " 12",
    "a_thread_id_and_an_underscore": "1_2",
    "a_thread_id_of_another_script": "١٢",
    "a_thread_id_past_64_bits": str(2**64),
}
for name, thread_id in NO_MESSAGE_ID.items():
    case(
        name,
        NO_REPLY,
        CALL,
        CONFIG,
        send(text("Confirmed."), thread_id=thread_id),
        created("Confirmed."),
    )

NOTHING = "send nothing"
case("an_empty_text", NOTHING, CALL, CONFIG, send(text("")))
case(
    "a_location",
    NOTHING,
    CALL,
    CONFIG,
    send({"type": "location", "latitude": 45.5, "longitude": -73.6}),
)
case(
    "a_template_without_a_body",
    NOTHING,
    CALL,
    CONFIG,
    send({"type": "template", "template_id": "code"}),
)
UNCACHED_CHANNEL = channel(UNCACHED, 0, "announcements", CATEGORY)
case(
    "an_empty_text_to_a_channel_not_in_the_cache",
    NOTHING,
    CALL,
    CONFIG,
    send(text(""), to=UNCACHED),
    found(UNCACHED_CHANNEL),
)
case(
    "an_empty_rich_message",
    NOTHING,
    CALL,
    CONFIG,
    send(rich("")),
    refused(400, "Cannot send an empty message", 50006),
)

# -- Before any request: the source, the recipient -------------------------------------------

BEFORE = "send before"
case("a_source_never_started", BEFORE, CALL, NOT_STARTED, send())
case("a_gateway_not_ready", BEFORE, CALL, NOT_READY, send())
NO_ID = {
    "a_channel_name": "general",
    "a_channel_mention": f"<#{GENERAL}>",
    "a_negative_id": f"-{GENERAL}",
    "an_id_and_a_sign": f"+{GENERAL}",
    "an_id_and_spaces": f" {GENERAL} ",
    "an_id_of_a_decimal_point": f"{GENERAL}.0",
    "an_empty_recipient": "",
    "digits_of_another_script": "١٣٠٠٠٠٠٠٠٠٠٠٠٠٠٠١١١",
    "an_id_past_64_bits": str(2**64),
}
for name, to in NO_ID.items():
    case(name, BEFORE, CALL, CONFIG, send(to=to))
case("an_integer_recipient", BEFORE, CALL, CONFIG, send(to=int(GENERAL)), created())
case(
    "the_largest_id",
    BEFORE,
    CALL,
    CONFIG,
    send(to=str(2**64 - 1)),
    refused(404, "Unknown Channel", 10003),
)
case("a_source_never_started_and_no_id", BEFORE, CALL, NOT_STARTED, send(to="general"))
# A data: URI that does not decode is refused before the channel is looked
# up, after the recipient is read.
case(
    "a_data_uri_that_does_not_decode_to_a_channel_not_in_the_cache",
    BEFORE,
    CALL,
    CONFIG,
    send(media(UNDECODED, "image/png"), to=UNCACHED),
)
case(
    "a_data_uri_past_ascii",
    BEFORE,
    CALL,
    CONFIG,
    send(media("data:image/png;base64,aGk=é", "image/png")),
)
case(
    "a_data_uri_that_does_not_decode_and_no_id",
    BEFORE,
    CALL,
    CONFIG,
    send(media(UNDECODED, "image/png"), to="general"),
)
# A URL that alone passes the 2000 characters of a content cannot be sent:
# refused as a data: URI that does not decode is, after the recipient is read.
case(
    "a_picture_by_a_url_past_2000_characters",
    BEFORE,
    CALL,
    CONFIG,
    send(media(picture_url(2001), caption="Look")),
)
case(
    "a_picture_by_a_url_past_2000_characters_to_a_channel_not_in_the_cache",
    BEFORE,
    CALL,
    CONFIG,
    send(media(picture_url(2001)), to=UNCACHED),
)
case(
    "a_picture_by_a_url_past_2000_characters_and_no_id",
    BEFORE,
    CALL,
    CONFIG,
    send(media(picture_url(2001)), to="general"),
)
# A composite's media alike, after one that can be sent, in a composite of
# its own included: refused before any part is sent, and before the channel
# is looked up.
case(
    "a_composite_whose_data_uri_does_not_decode",
    BEFORE,
    CALL,
    CONFIG,
    send(
        composite(
            text("Here it is"),
            media(data_uri(PNG, "image/png"), "image/png"),
            composite(media(UNDECODED, "image/png")),
        ),
        to=UNCACHED,
    ),
)
case(
    "a_composite_whose_picture_url_passes_2000_characters",
    BEFORE,
    CALL,
    CONFIG,
    send(
        composite(text("Here it is"), media(PICTURE), media(picture_url(2001))),
        to=UNCACHED,
    ),
)

# -- Where the channel is found ---------------------------------------------------------------

CHANNEL = "send channel"
case(
    "a_channel_not_in_the_cache",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    found(UNCACHED_CHANNEL),
    created(channel_id=UNCACHED),
)
case(
    "a_direct_message_channel",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=DM),
    found(dm_channel(DM, PERSON_AUTHOR)),
    created(channel_id=DM),
)
case(
    "an_unknown_channel",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    refused(404, "Unknown Channel", 10003),
)
case(
    "a_channel_the_bot_cannot_read",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    refused(403, "Missing Access", 50001),
)
case(
    "a_channel_read_failing",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    *(SERVER_ERROR,) * 5,
)
case(
    "a_channel_read_unavailable",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    page("upstream connect error", 503, "text/plain"),
)

# A channel that takes no message (no discord.abc.Messageable: a category,
# a forum, a media channel) is refused once it is found, before the
# content is read.
case("a_category", CHANNEL, CALL, CONFIG, send(to=CATEGORY))
case("an_empty_text_to_a_category", CHANNEL, CALL, CONFIG, send(text(""), to=CATEGORY))
case("a_forum", CHANNEL, CALL, EVERY_KIND_CONFIG, send(to=FORUM))
case("a_media_channel", CHANNEL, CALL, EVERY_KIND_CONFIG, send(to=MEDIA))
case(
    "a_forum_not_in_the_cache",
    CHANNEL,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    found(channel(UNCACHED, 15, "questions", CATEGORY)),
)
case(
    "a_directory_channel",
    CHANNEL,
    CALL,
    EVERY_KIND_CONFIG,
    send(to=DIRECTORY),
    found(channel(DIRECTORY, 14, "directory", CATEGORY)),
)

# -- What Discord answers a send ------------------------------------------------------------

ANSWER = "send answer"
case(
    "a_send_forbidden",
    ANSWER,
    CALL,
    CONFIG,
    send(),
    refused(403, "Missing Permissions", 50013),
)
LONG = "x" * 2001
case(
    "a_text_past_2000_characters",
    ANSWER,
    CALL,
    CONFIG,
    send(text(LONG)),
    refused(
        400,
        "Invalid Form Body",
        50035,
        errors={
            "content": {
                "_errors": [
                    {"code": "BASE_TYPE_MAX_LENGTH", "message": "Must be 2000 or fewer in length."}
                ]
            }
        },
    ),
)
RATE_LIMITED = {
    "message": "You are being rate limited.",
    "retry_after": 0.716,
    "global": False,
}
LIMIT_HEADERS = {
    "x-ratelimit-limit": "5",
    "x-ratelimit-remaining": "0",
    "x-ratelimit-reset": "1767225600.716",
    "x-ratelimit-reset-after": "0.716",
    "x-ratelimit-bucket": "8f3c2b1a0e9d7c6b5a4f3e2d1c0b9a87",
    "x-ratelimit-scope": "user",
}
case(
    "a_rate_limit_then_sent",
    ANSWER,
    CALL,
    CONFIG,
    send(),
    answer(RATE_LIMITED, 429, via="1.1 google", **{"retry-after": "1"}, **LIMIT_HEADERS),
    created(),
)
case(
    "a_rate_limit_without_via",
    ANSWER,
    CALL,
    CONFIG,
    send(),
    answer(RATE_LIMITED, 429, **{"retry-after": "1"}, **LIMIT_HEADERS),
)
case(
    "a_bucket_emptied_by_the_send",
    ANSWER,
    CALL,
    CONFIG,
    send(),
    Reply(
        status=200,
        headers={
            "content-type": "application/json",
            **LIMIT_HEADERS,
            "x-ratelimit-reset": "1767225601.5",
            "x-ratelimit-reset-after": "1.5",
        },
        body=message(SENT, GENERAL, BOT_AUTHOR, "Your order has shipped."),
    ),
)
case("a_server_error_then_sent", ANSWER, CALL, CONFIG, send(), SERVER_ERROR, created())
BAD_GATEWAY = page("<html><body><h1>502 Bad Gateway</h1></body></html>", 502)
case("bad_gateways_to_the_end", ANSWER, CALL, CONFIG, send(), *(BAD_GATEWAY,) * 5)
case(
    "a_service_unavailable",
    ANSWER,
    CALL,
    CONFIG,
    send(),
    refused(503, "Service Unavailable", 0),
)

# -- The transport -----------------------------------------------------------------------------

TRANSPORT = "send transport"
case("the_connection_refused", TRANSPORT, CALL, CONFIG, send(), REFUSED)
case("the_read_timed_out", TRANSPORT, CALL, CONFIG, send(), TIMED_OUT)
case("the_connection_lost", TRANSPORT, CALL, CONFIG, send(), Reply(failure=LOST))
case("the_channel_read_refused", TRANSPORT, CALL, CONFIG, send(to=UNCACHED), REFUSED)
case("the_channel_read_timed_out", TRANSPORT, CALL, CONFIG, send(to=UNCACHED), TIMED_OUT)
case(
    "the_channel_read_lost",
    TRANSPORT,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    *(Reply(failure=LOST),) * 2,
)
case(
    "the_channel_read_lost_then_found",
    TRANSPORT,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    Reply(failure=LOST),
    found(UNCACHED_CHANNEL),
    created(channel_id=UNCACHED),
)
case("the_connection_reset", TRANSPORT, CALL, CONFIG, send(), Reply(failure=RESET))
case(
    "the_channel_read_reset",
    TRANSPORT,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    *(Reply(failure=RESET),) * 2,
)
case("the_answer_cut", TRANSPORT, CALL, CONFIG, send(), half(created().body, LOST))
case(
    "the_channel_read_cut",
    TRANSPORT,
    CALL,
    CONFIG,
    send(to=UNCACHED),
    half(UNCACHED_CHANNEL, LOST),
)

# -- A reaction --------------------------------------------------------------------------------

REACTION = "reaction"
case("a_reaction", REACTION, CALL, CONFIG, reaction(), EARLIER_MESSAGE, NO_CONTENT)
case(
    "a_reaction_of_a_custom_emoji",
    REACTION,
    CALL,
    CONFIG,
    reaction(f"party:{EMOJI}"),
    EARLIER_MESSAGE,
    NO_CONTENT,
)
case(
    "a_reaction_of_a_custom_emoji_as_written_in_a_message",
    REACTION,
    CALL,
    CONFIG,
    reaction(f"<:party:{EMOJI}>"),
    EARLIER_MESSAGE,
    NO_CONTENT,
)
case(
    "a_reaction_in_a_channel_not_in_the_cache",
    REACTION,
    CALL,
    CONFIG,
    reaction(channel_id=UNCACHED),
    found(UNCACHED_CHANNEL),
    found(message(EARLIER, UNCACHED, PERSON_AUTHOR, "Can you confirm?")),
    NO_CONTENT,
)
case("a_reaction_with_no_source_started", REACTION, CALL, NOT_STARTED, reaction())
case(
    "a_reaction_to_an_unknown_message",
    REACTION,
    CALL,
    CONFIG,
    reaction(),
    refused(404, "Unknown Message", 10008),
)
case(
    "a_reaction_in_an_unknown_channel",
    REACTION,
    CALL,
    CONFIG,
    reaction(channel_id=UNCACHED),
    refused(404, "Unknown Channel", 10003),
)
case(
    "a_reaction_of_an_unknown_emoji",
    REACTION,
    CALL,
    CONFIG,
    reaction("notanemoji"),
    EARLIER_MESSAGE,
    refused(400, "Unknown Emoji", 10014),
)
case(
    "a_reaction_forbidden",
    REACTION,
    CALL,
    CONFIG,
    reaction(),
    EARLIER_MESSAGE,
    refused(403, "Missing Permissions", 50013),
)
case("a_reaction_in_a_channel_of_no_id", REACTION, CALL, CONFIG, reaction(channel_id="general"))
# An id that is no Discord id raises before any request, before the source
# is asked whether it is connected.
case(
    "a_reaction_in_a_channel_of_a_signed_id",
    REACTION,
    CALL,
    CONFIG,
    reaction(channel_id=f"+{GENERAL}"),
)
case("a_reaction_to_a_message_of_no_id", REACTION, CALL, CONFIG, reaction(message_id="abc"))
case(
    "a_reaction_to_a_message_id_past_64_bits",
    REACTION,
    CALL,
    CONFIG,
    reaction(message_id=str(2**64)),
)
case(
    "a_reaction_of_no_id_with_no_source_started",
    REACTION,
    CALL,
    NOT_STARTED,
    reaction(channel_id="general"),
)
case(
    "a_reaction_s_message_read_cut",
    REACTION,
    CALL,
    CONFIG,
    reaction(),
    half(EARLIER_MESSAGE.body, LOST),
)
case(
    "a_reaction_s_answer_cut",
    REACTION,
    CALL,
    CONFIG,
    reaction(),
    EARLIER_MESSAGE,
    half({"message": "Reaction added.", "code": 0}, LOST),
)

# A reaction in a channel that takes no message (no discord.abc.Messageable)
# is dropped once the channel is found, as one in a channel the bot cannot
# find: no message is read, no reaction put.
case("a_reaction_in_a_category", REACTION, CALL, CONFIG, reaction(channel_id=CATEGORY))
case("a_reaction_in_a_forum", REACTION, CALL, EVERY_KIND_CONFIG, reaction(channel_id=FORUM))
case(
    "a_reaction_in_a_media_channel",
    REACTION,
    CALL,
    EVERY_KIND_CONFIG,
    reaction(channel_id=MEDIA),
)
NOT_MESSAGEABLE = [
    ("category", channel(UNCACHED, 4, "Archive")),
    ("forum", channel(UNCACHED, 15, "questions", CATEGORY)),
    ("media_channel", channel(UNCACHED, 16, "gallery", CATEGORY)),
]
for kind, uncached in NOT_MESSAGEABLE:
    case(
        f"a_reaction_in_a_{kind}_not_in_the_cache",
        REACTION,
        CALL,
        CONFIG,
        reaction(channel_id=UNCACHED),
        found(uncached),
    )

TIMED_OUT_NOTE = (
    "The fake reads the request and never answers. discord.py's session waits 300 s "
    "in all (aiohttp's default, which its timeouts say); the case shortens that to "
    "0.2 s once the source is connected, so the wait ends at once."
)
REFUSED_NOTE = (
    "No fake listens where the request goes: the request is written as aiohttp held "
    "it when it asked for the connection."
)
LOST_AGAIN_NOTE = (
    "aiohttp sends a request of an idempotent method (a GET, a PUT) once more when its "
    "connection is lost, before discord.py reads the failure; a connection refused or a "
    "timeout it does not send again."
)
RESET_NOTE = (
    "The fake reads the request and closes its connection with no linger: the client "
    "reads a reset (ECONNRESET, errno 104 on Linux, which aiohttp's words carry). "
    "aiohttp sends a GET once more, as for a connection lost."
)
CUT_NOTE = (
    "The fake answers the head, then the first half of the body in one chunk, then "
    "drops the connection before the chunk that ends the body: aiohttp raises "
    "ClientPayloadError, and sends no request again, an idempotent one included."
)
annotate(
    CASES,
    "note",
    {
        "the_read_timed_out": TIMED_OUT_NOTE,
        "the_channel_read_timed_out": TIMED_OUT_NOTE,
        "the_connection_refused": REFUSED_NOTE,
        "the_channel_read_refused": REFUSED_NOTE,
        "the_channel_read_lost": LOST_AGAIN_NOTE,
        "the_channel_read_lost_then_found": LOST_AGAIN_NOTE,
        "the_connection_reset": RESET_NOTE,
        "the_channel_read_reset": RESET_NOTE,
        "the_answer_cut": CUT_NOTE,
        "the_channel_read_cut": CUT_NOTE,
        "a_reaction_s_message_read_cut": CUT_NOTE,
        "a_reaction_s_answer_cut": CUT_NOTE,
        "a_channel_read_failing": (
            "discord.py tries a 500, 502, 504 or 524 five times, waiting 1 + 2 x the tries "
            "already made after each, the last included, then raises."
        ),
        "a_rate_limit_without_via": (
            "discord.py reads a 429 without a Via header as Cloudflare's ban, and raises it "
            "without a wait."
        ),
        "a_bucket_emptied_by_the_send": (
            "The answer says the bucket is empty: discord.py waits its reset-after before "
            "send returns."
        ),
    },
)
annotate(
    CASES,
    "questioned",
    {
        "an_empty_text_to_a_channel_not_in_the_cache": (
            "A difference to decide: the channel is looked up before the content is read, so "
            "an empty message to a channel the cache does not hold asks Discord for the "
            "channel first."
        ),
    },
)
