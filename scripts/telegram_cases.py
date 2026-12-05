"""The cases ``generate_telegram_cases.py`` runs on RoomKit's Python
Telegram provider, each a call of ``TelegramBotProvider`` against a fake of
the Bot API (``POST <server>/bot<token>/<method>``, JSON or a multipart
form; ``GET <server>/file/bot<token>/<path>`` for a file):

- ``send``: what it sends of a room's message, by its content (a text's
  Markdown rendered and split, a long code block as a document, a rich
  message's buttons, a media, a location, a video, an audio), and the
  result it gives;
- the Bot API's other methods (``get_me`` to ``download_file``), and what
  each reads of an answer: Telegram's refusal, an answer of no Bot API
  shape, a failure of the transport.

A request names its method (``method``) and holds its arguments, as the
replay's ``harness::telegram::Asked`` reads them.
"""

from __future__ import annotations

import json
from typing import Any

from sms_capture import composite, media, picture, rich, text
from wire_capture import KEY, REFUSED, RESET, TIMED_OUT, Case, Reply, answer, page, registrar

CASES: list[Case] = []
case = registrar(CASES)

CALL = "telegram_call"
CHAT = "-100777"
CONFIG = {"bot_token": KEY, "webhook_secret": "placeholder-not-a-secret"}
NO_SECRET = {"bot_token": KEY}
LONG_CODE = "\n".join(f"step_{n} = {n}" for n in range(45))


def send(content: dict[str, Any] | None = None, to: str = CHAT) -> dict[str, Any]:
    content = content if content is not None else text("Your order has shipped.")
    return {"method": "send", "content": content, "to": to}


def ok(result: Any) -> Reply:
    return answer({"ok": True, "result": result})


def message(message_id: Any = 42, **fields: Any) -> Reply:
    return ok({"message_id": message_id, "date": 1, "chat": {"id": -100777}, **fields})


def refused(status: int, body: Any) -> Reply:
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def telegram_error(code: Any = 400, words: Any = "Bad Request: chat not found") -> dict[str, Any]:
    return {"ok": False, "error_code": code, "description": words}


SENT = "send"

# -- A room's message, by its content ---------------------------------------------------

case("a_plain_text", SENT, CALL, CONFIG, send(), message())
case("a_markdown_text", SENT, CALL, CONFIG, send(text("# Title\n\n**bold** and `code`")), message())
case(
    "a_table",
    SENT,
    CALL,
    CONFIG,
    send(text("| a | b |\n|---|---|\n| 1 | 2 |")),
    message(),
)
case(
    "a_text_beyond_ascii",
    SENT,
    CALL,
    CONFIG,
    send(text("Votre commande est partie ✓ \U0001f4e6 **à bientôt**")),
    message(),
)
case(
    "a_long_text_in_two_messages",
    SENT,
    CALL,
    CONFIG,
    send(text("\n".join("line %d " % n + "lorem ipsum " * 10 for n in range(60)))),
    message(1),
    message(2),
)
case(
    "a_long_code_block_as_a_document",
    SENT,
    CALL,
    CONFIG,
    send(text(f"Here:\n\n```python\n# app.py\n{LONG_CODE}\n```\n\nDone.")),
    message(1),
    message(2),
    message(3),
)
case(
    "a_long_code_block_of_another_language",
    SENT,
    CALL,
    CONFIG,
    send(text(f"```rust\n{LONG_CODE}\n```")),
    message(5),
)
case(
    "the_second_message_refused",
    SENT,
    CALL,
    CONFIG,
    send(text(f"A\n\n```\n{LONG_CODE}\n```\n\nB")),
    message(1),
    refused(400, telegram_error(400, "Bad Request: file is too big")),
)
case("a_text_that_renders_to_nothing", SENT, CALL, CONFIG, send(text("<div>x</div>")), message())
case("an_empty_text", SENT, CALL, CONFIG, send(text("")))
case("a_system_message", SENT, CALL, CONFIG, send({"type": "system", "body": "Closed.", "code": "c"}), message())
case(
    "a_template_and_its_body",
    SENT,
    CALL,
    CONFIG,
    send({"type": "template", "template_id": "code", "body": "Your code is **1234**."}),
    message(),
)
case("a_template_without_a_body", SENT, CALL, CONFIG, send({"type": "template", "template_id": "c"}))
# -- A composite: part by part, in order, each as that part alone is sent (RMK-2462) -------

case("a_composite", SENT, CALL, CONFIG, send(composite(text("Hello"), text("there"))), message(1), message(2))
case(
    "a_composite_of_a_text_and_a_picture",
    SENT,
    CALL,
    CONFIG,
    send(composite(text("Here it is:"), media("https://cdn.example.com/p/0.jpg", caption="Look"))),
    message(1),
    message(2),
)
case(
    "a_composite_of_a_data_uri_picture",
    SENT,
    CALL,
    CONFIG,
    send(composite(text("Here it is:"), media("data:image/png;base64,iVBORw0KGgo=", "image/png", caption="Look"))),
    message(1),
    message(2),
)
case(
    "a_composite_within_a_composite",
    SENT,
    CALL,
    CONFIG,
    send(
        composite(
            text("First"),
            composite(text("Second"), {"type": "location", "latitude": 45.5, "longitude": -73.6}),
            text(""),
            {"type": "audio", "url": "https://cdn.example.com/a.ogg"},
        )
    ),
    message(1),
    message(2),
    message(3),
    message(4),
)
# Once a part went out, a failure is final and names what went out (partly_sent).
case(
    "a_composite_whose_second_part_is_refused",
    SENT,
    CALL,
    CONFIG,
    send(composite(text("Here it is:"), media("https://cdn.example.com/p/0.jpg"), text("Bye"))),
    message(1),
    refused(400, telegram_error(400, "Bad Request: wrong file identifier/HTTP URL specified")),
)
# What cannot be sent is refused before any message.
case("a_composite_of_nothing", SENT, CALL, CONFIG, send(composite(text(""), rich(""))))
case(
    "a_composite_holding_a_reference",
    SENT,
    CALL,
    CONFIG,
    send(composite(text("Here it is:"), media("app-media://photo-42", "image/png"))),
)
case(
    "a_composite_holding_a_data_uri_that_does_not_decode",
    SENT,
    CALL,
    CONFIG,
    send(composite(text("Here it is:"), media("data:image/png;base64,@@", "image/png"))),
)

# -- A text as Rich Messages (``rich_messages=True``) -----------------------------------

RICH = {**CONFIG, "rich_messages": True}
# A text past one Rich Message's 32,768 bytes: it goes in two.
RICH_LONG = "\n\n".join(f"Paragraph {n}: " + "lorem ipsum " * 30 for n in range(100))

case("rich_messages_asked", SENT, CALL, RICH, send(text("# Title\n\n**bold**")), message(9))
case("rich_messages_in_two", SENT, CALL, RICH, send(text(RICH_LONG)), message(9), message(10))
case(
    "rich_messages_the_first_refused",
    SENT,
    CALL,
    RICH,
    send(text("# Title\n\n**bold**")),
    refused(400, telegram_error(400, "Bad Request: method not found")),
    message(11),
)
case(
    "rich_messages_the_first_not_answered",
    SENT,
    CALL,
    RICH,
    send(text("A [link](https://example.com) and a | b")),
    refused(502, "Bad Gateway"),
    message(12),
)
# The fallback sends the text again: it follows a first Rich Message refused with an
# HTTP status, as above, never one that may have gone out (RMK-2463; roomkit RMK-2414).
case("rich_messages_the_first_timed_out", SENT, CALL, RICH, send(text("# Title\n\n**bold**")), TIMED_OUT)
case("rich_messages_the_first_reset", SENT, CALL, RICH, send(text("# Title\n\n**bold**")), Reply(failure=RESET))
case(
    "rich_messages_the_first_unreadable",
    SENT,
    CALL,
    RICH,
    send(text("# Title\n\n**bold**")),
    page("<html>captive portal</html>", 200),
)
# A later part's first Rich Message: once a message went out, its failure is final.
case(
    "rich_messages_a_composite_whose_second_text_timed_out",
    SENT,
    CALL,
    RICH,
    send(composite(text("# Title"), text("**bold**"))),
    message(9),
    TIMED_OUT,
)
case(
    "rich_messages_the_second_refused",
    SENT,
    CALL,
    RICH,
    send(text(RICH_LONG)),
    message(9),
    refused(429, telegram_error(429, "Too Many Requests: retry after 3")),
)
case(
    "rich_messages_of_nothing",
    SENT,
    CALL,
    RICH,
    send(text("[foo]: https://example.com")),
    message(13),
)
case(
    "rich_messages_unconverted",
    SENT,
    CALL,
    RICH,
    send(text("```" + "l" * 33000 + "\ncode\n```")),
    message(14),
)
case(
    "rich_messages_of_a_rich_content",
    SENT,
    CALL,
    RICH,
    send(rich("**Pick one**", buttons=[{"text": "Yes", "callback_data": "yes"}])),
    message(15),
)
case(
    "a_rich_message_and_its_buttons",
    SENT,
    CALL,
    CONFIG,
    send(
        rich(
            "**Pick one**",
            buttons=[
                {"text": "Yes", "callback_data": "yes"},
                {"text": "Site", "url": "https://example.com"},
                {"text": "Both", "callback_data": "b", "url": "https://example.com"},
                {"text": "", "callback_data": "dropped"},
                {"text": "No action"},
            ],
        )
    ),
    message(),
)
case("a_rich_message_and_its_plain_text", SENT, CALL, CONFIG, send(rich("<b>Hi</b>", plain_text="_Hi_")), message())
case("an_empty_rich_message", SENT, CALL, CONFIG, send(rich("")))
case("a_picture", SENT, CALL, CONFIG, send(media("https://cdn.example.com/p/0.jpg", caption="Look")), message())
case("a_picture_without_caption", SENT, CALL, CONFIG, send(media("https://cdn.example.com/p/0.png", "image/png")), message())
case(
    "a_document",
    SENT,
    CALL,
    CONFIG,
    send(media("https://cdn.example.com/d/0.pdf", "application/pdf", caption="Invoice")),
    message(),
)
case("a_location", SENT, CALL, CONFIG, send({"type": "location", "latitude": 45.5, "longitude": -73.6}), message())
case("a_video", SENT, CALL, CONFIG, send({"type": "video", "url": "https://cdn.example.com/v.mp4"}), message())
case("an_audio", SENT, CALL, CONFIG, send({"type": "audio", "url": "https://cdn.example.com/a.ogg"}), message())

# -- A media held as a data: URI: its bytes uploaded, multipart (RMK-2432) ------------------

PNG = "iVBORw0KGgo="
PDF = "JVBERi0xLjQ="
case(
    "a_picture_of_a_data_uri",
    SENT,
    CALL,
    CONFIG,
    send(media(f"data:image/png;base64,{PNG}", "image/png", caption="Look")),
    message(),
)
case(
    "a_document_of_a_data_uri_and_its_name",
    SENT,
    CALL,
    CONFIG,
    send(media(f"data:application/pdf;base64,{PDF}", "application/pdf", filename="invoice.pdf", caption="Invoice")),
    message(),
)
# A data: URI that names no type is uploaded as the media's.
case("a_data_uri_of_no_type", SENT, CALL, CONFIG, send(media(f"data:;base64,{PDF}", "application/pdf")), message())
# A payload is base64 where the header's last parameter says so, in any case; else
# percent-encoded octets, a % that starts no escape kept as it is.
case(
    "a_data_uri_of_percent_encoded_text",
    SENT,
    CALL,
    CONFIG,
    send(media("data:text/plain;charset=utf-8,Caf%C3%A9 %2Fmenu 100%", "text/plain")),
    message(),
)
case("a_data_uri_marked_base64_in_capitals", SENT, CALL, CONFIG, send(media(f"data:image/png;BASE64,{PNG}", "image/png")), message())
case("a_data_uri_wrapped_and_unpadded", SENT, CALL, CONFIG, send(media("data:image/png;base64,iVBO\nRw0K\r\nGgo", "image/png")), message())
# A tab is the one control character a form part's header holds.
case("a_data_uri_whose_type_ends_in_a_tab", SENT, CALL, CONFIG, send(media(f"data:image/png\t;base64,{PNG}", "image/png")), message())
case(
    "a_data_uri_whose_name_holds_a_quote",
    SENT,
    CALL,
    CONFIG,
    send(media(f"data:image/png;base64,{PNG}", "image/png", filename='say "cheese".png')),
    message(),
)
case("a_video_of_a_data_uri", SENT, CALL, CONFIG, send({"type": "video", "url": "data:video/mp4;base64,AAAAGGZ0eXBtcDQy"}), message())
case("an_audio_of_a_data_uri", SENT, CALL, CONFIG, send({"type": "audio", "url": "data:audio/ogg;base64,T2dnUw=="}), message())
# What cannot be uploaded is refused with invalid_media before any request.
case("a_data_uri_that_does_not_decode", SENT, CALL, CONFIG, send(media("data:image/png;base64,@@", "image/png")))
case(
    "a_data_uri_whose_type_holds_a_control_character",
    SENT,
    CALL,
    CONFIG,
    send(media(f"data:image/png\x01;base64,{PNG}", "image/png")),
)
case("a_reference", SENT, CALL, CONFIG, send(media("app-media://photo-42", "image/png")))

# -- What Telegram answers a send ---------------------------------------------------

ANSWER = "send answer"
case("an_answer_of_201", ANSWER, CALL, CONFIG, send(), answer({"ok": True, "result": {"message_id": 7}}, 201))
case("a_message_id_that_is_text", ANSWER, CALL, CONFIG, send(), message("7"))
case("a_message_id_that_is_a_boolean", ANSWER, CALL, CONFIG, send(), message(True))
case("a_result_without_a_message_id", ANSWER, CALL, CONFIG, send(), ok({"date": 1}))
case("a_result_that_is_true", ANSWER, CALL, CONFIG, send(), ok(True))
case("no_result", ANSWER, CALL, CONFIG, send(), answer({"ok": True}))
case("an_answer_that_is_a_list", ANSWER, CALL, CONFIG, send(), answer([]))
case("an_answer_of_no_json", ANSWER, CALL, CONFIG, send(), page("<html>proxy</html>", 200))
case("ok_false_with_its_code", ANSWER, CALL, CONFIG, send(), answer(telegram_error(403, "Forbidden: bot was blocked")))
case("ok_false_with_a_code_of_text", ANSWER, CALL, CONFIG, send(), answer(telegram_error("403")))
case("ok_false_with_a_boolean_code", ANSWER, CALL, CONFIG, send(), answer(telegram_error(True)))
case("ok_false_without_words", ANSWER, CALL, CONFIG, send(), answer({"ok": False, "error_code": 400}))
case("ok_false_with_words_of_no_text", ANSWER, CALL, CONFIG, send(), answer(telegram_error(400, 7)))
# Its error_code is the status it stands for: a rate limit may pass on a retry (RMK-2404).
case("ok_false_of_a_rate_limit", ANSWER, CALL, CONFIG, send(), answer(telegram_error(429, "Too Many Requests: retry after 3")))
case("ok_that_is_one", ANSWER, CALL, CONFIG, send(), answer({"ok": 1, "result": {"message_id": 1}}))

REFUSED_SEND = "send refused"
case("a_refusal_of_400", REFUSED_SEND, CALL, CONFIG, send(), refused(400, telegram_error()))
case("a_refusal_of_401", REFUSED_SEND, CALL, CONFIG, send(), refused(401, telegram_error(401, "Unauthorized")))
# A refusal is declared by the status it came with, not by the code its body names (RMK-2404).
case("a_refusal_whose_code_is_not_its_status", REFUSED_SEND, CALL, CONFIG, send(), refused(502, telegram_error()))
case("a_refusal_of_429", REFUSED_SEND, CALL, CONFIG, send(), refused(429, {**telegram_error(429, "Too Many Requests: retry after 3"), "parameters": {"retry_after": 3}}))
case("a_refusal_without_a_code", REFUSED_SEND, CALL, CONFIG, send(), refused(500, {"description": "oops"}))
case("a_refusal_without_words", REFUSED_SEND, CALL, CONFIG, send(), refused(502, {"error_code": 502}))
case("a_refusal_with_a_null_code", REFUSED_SEND, CALL, CONFIG, send(), refused(400, {"error_code": None}))
case("a_refusal_that_is_a_list", REFUSED_SEND, CALL, CONFIG, send(), refused(400, [1]))
case("a_refusal_of_no_json", REFUSED_SEND, CALL, CONFIG, send(), page("Bad gateway", 502))
case("a_redirect", REFUSED_SEND, CALL, CONFIG, send(), Reply(status=302, headers={"location": "https://elsewhere.example"}, text=""))
case("the_connection_refused", REFUSED_SEND, CALL, CONFIG, send(), REFUSED)
case("the_read_timed_out", REFUSED_SEND, CALL, CONFIG, send(), TIMED_OUT)

# -- A change of a message it sent, by Telegram's ids (RMK-2456) --------------------------

CHANGE = "change"
TARGET = "evt-target"
MANY = [str(1000 + n) for n in range(150)]


def edit(new: dict[str, Any], ids: list[str] | None = None) -> dict[str, Any]:
    """An edit of the message the ids name, as the room delivers it."""
    return {
        "type": "edit",
        "target_event_id": TARGET,
        "new_content": new,
        "target_provider_message_ids": ids,
    }


def delete(ids: list[str] | None) -> dict[str, Any]:
    """A delete of the messages the ids name, as the room delivers it."""
    return {"type": "delete", "target_event_id": TARGET, "target_provider_message_ids": ids}


EDITED = message(42, text="Your order has shipped.", edit_date=2)
case("an_edit_by_telegram_s_id", CHANGE, CALL, CONFIG, send(edit(text("Your order has shipped."), ["42"])), EDITED)
case(
    "an_edit_rendered_as_a_message_is",
    CHANGE,
    CALL,
    CONFIG,
    send(edit(text("Your order has **shipped**."), ["42"])),
    EDITED,
)
case(
    "an_edit_refused",
    CHANGE,
    CALL,
    CONFIG,
    send(edit(text("Same."), ["42"])),
    refused(400, telegram_error(400, "Bad Request: message is not modified")),
)
case(
    "an_edit_of_an_id_that_is_not_a_number",
    CHANGE,
    CALL,
    CONFIG,
    send(edit(text("Fixed."), ["m-42"])),
    refused(400, telegram_error(400, "Bad Request: message_id is invalid")),
)
case("an_edit_of_several_messages", CHANGE, CALL, CONFIG, send(edit(text("Fixed."), ["42", "43"])))
case("an_edit_to_a_picture", CHANGE, CALL, CONFIG, send(edit(media(picture(1)), ["42"])))
case("an_edit_naming_no_message", CHANGE, CALL, CONFIG, send(edit(text("Fixed."))))
case("a_delete_of_one_message", CHANGE, CALL, CONFIG, send(delete(["42"])), ok(True))
case("a_delete_of_a_split_message", CHANGE, CALL, CONFIG, send(delete(["42", "43"])), ok(True))
case("a_delete_of_more_than_a_hundred", CHANGE, CALL, CONFIG, send(delete(MANY)), ok(True), ok(True))
case(
    "a_delete_refused_in_its_second_batch",
    CHANGE,
    CALL,
    CONFIG,
    send(delete(MANY)),
    ok(True),
    refused(400, telegram_error(400, "Bad Request: message can't be deleted")),
)
case(
    "a_delete_whose_answer_is_not_true",
    CHANGE,
    CALL,
    CONFIG,
    send(delete(["42"])),
    message(42),
)
case("a_delete_naming_no_message", CHANGE, CALL, CONFIG, send(delete([])))

# A change tried again after a try that timed out, the same event sent
# twice as a delivery's retry sends it (HITL 27ccc950). Telegram's answers
# to a change already made, as its Bot API server words them
# (tdlib/telegram-bot-api, Client.cpp): MESSAGE_NOT_MODIFIED, and the check
# of "message to delete".
NOT_MODIFIED = (
    "Bad Request: message is not modified: specified new message content and reply markup "
    "are exactly the same as a current content and reply markup of the message"
)
NOT_FOUND = "Bad Request: message to delete not found"
EDIT_AGAIN = {**send(edit(text("Your order has shipped."), ["42"])), "twice": True}
DELETE_AGAIN = {**send(delete(["42"])), "twice": True}
case(
    "an_edit_retried_after_a_timeout_already_made",
    CHANGE,
    CALL,
    CONFIG,
    EDIT_AGAIN,
    TIMED_OUT,
    refused(400, telegram_error(400, NOT_MODIFIED)),
)
case(
    "a_delete_retried_after_a_timeout_already_made",
    CHANGE,
    CALL,
    CONFIG,
    DELETE_AGAIN,
    TIMED_OUT,
    refused(400, telegram_error(400, NOT_FOUND)),
)
case(
    "a_split_delete_retried_after_a_timeout",
    CHANGE,
    CALL,
    CONFIG,
    {**send(delete(["42", "43"])), "twice": True},
    TIMED_OUT,
    ok(True),
)
case(
    "an_edit_retried_after_a_refusal_not_modified",
    CHANGE,
    CALL,
    CONFIG,
    EDIT_AGAIN,
    refused(502, telegram_error(502, "Bad Gateway")),
    refused(400, telegram_error(400, NOT_MODIFIED)),
)
case(
    "a_delete_not_found_without_a_timeout",
    CHANGE,
    CALL,
    CONFIG,
    send(delete(["42"])),
    refused(400, telegram_error(400, NOT_FOUND)),
)
case(
    "an_edit_retried_after_a_timeout_and_refused",
    CHANGE,
    CALL,
    CONFIG,
    EDIT_AGAIN,
    TIMED_OUT,
    refused(400, telegram_error(400, "Bad Request: message to edit not found")),
)

# -- The Bot API's other methods ----------------------------------------------------------

API = "api"
BOT = {"id": 123, "is_bot": True, "first_name": "Bot", "username": "demo_bot"}
case("get_me", API, CALL, CONFIG, {"method": "get_me"}, ok(BOT))
case("get_me_refused", API, CALL, CONFIG, {"method": "get_me"}, refused(401, telegram_error(401, "Unauthorized")))
case("get_me_of_no_bot", API, CALL, CONFIG, {"method": "get_me"}, ok({"id": "123", "is_bot": True, "first_name": "Bot"}))
case("get_me_without_is_bot", API, CALL, CONFIG, {"method": "get_me"}, ok({"id": 1, "first_name": "Bot"}))
UPDATES = [{"update_id": 1, "message": {"message_id": 1, "text": "hi"}}]
case("get_updates", API, CALL, CONFIG, {"method": "get_updates", "limit": 100, "offset": None}, ok(UPDATES))
case("get_updates_from_an_offset", API, CALL, CONFIG, {"method": "get_updates", "limit": 5, "offset": 2}, ok([]))
case("get_updates_of_no_list", API, CALL, CONFIG, {"method": "get_updates", "limit": 100, "offset": None}, ok({}))
case("get_updates_without_ids", API, CALL, CONFIG, {"method": "get_updates", "limit": 100, "offset": None}, ok([{"message": {}}]))


def webhook(secret: Any = None, then_verify: Any = None, **more: Any) -> dict[str, Any]:
    return {
        "method": "set_webhook",
        "url": "https://bot.example.com/hook",
        "secret": secret,
        "allowed_updates": more.get("allowed_updates"),
        "drop_pending_updates": more.get("drop_pending_updates", False),
        "then_verify": then_verify,
    }


case("set_webhook_with_the_config_secret", API, CALL, CONFIG, webhook(then_verify="placeholder-not-a-secret"), ok(True))
case("set_webhook_with_a_new_secret", API, CALL, CONFIG, webhook("rotated-secret", "rotated-secret"), ok(True))
case("set_webhook_new_secret_old_header", API, CALL, CONFIG, webhook("rotated-secret", "placeholder-not-a-secret"), ok(True))
case("set_webhook_refused_keeps_the_secret", API, CALL, CONFIG, webhook("rotated-secret", "placeholder-not-a-secret"), refused(400, telegram_error(400, "Bad Request: bad webhook")))
case("set_webhook_without_any_secret", API, CALL, NO_SECRET, webhook(then_verify="anything"), ok(True))
case("set_webhook_with_an_empty_secret", API, CALL, CONFIG, webhook("", "placeholder-not-a-secret"), ok(True))
case(
    "set_webhook_with_its_options",
    API,
    CALL,
    CONFIG,
    webhook(allowed_updates=["message", "callback_query"], drop_pending_updates=True),
    ok(True),
)
case("set_webhook_answered_with_no_true", API, CALL, CONFIG, webhook(), ok({"ok": 1}))
case("delete_webhook", API, CALL, CONFIG, {"method": "delete_webhook", "drop_pending_updates": False}, ok(True))
case("delete_webhook_dropping", API, CALL, CONFIG, {"method": "delete_webhook", "drop_pending_updates": True}, ok(True))
case("leave_chat", API, CALL, CONFIG, {"method": "leave_chat", "chat_id": CHAT}, ok(True))
case("send_message_as_it_stands", API, CALL, CONFIG, {"method": "send_message", "chat_id": CHAT, "text": "**not bold**"}, message())
case("send_force_reply", API, CALL, CONFIG, {"method": "send_force_reply", "chat_id": CHAT, "text": "Your name?"}, message(77))
case("send_chat_action", API, CALL, CONFIG, {"method": "send_chat_action", "chat_id": CHAT, "action": "typing"}, ok(True))
case("send_chat_action_answered_with_a_message", API, CALL, CONFIG, {"method": "send_chat_action", "chat_id": CHAT, "action": "upload_photo"}, message())
case("answer_callback_query", API, CALL, CONFIG, {"method": "answer_callback_query", "callback_query_id": "cq-1", "text": ""}, ok(True))
case("answer_callback_query_with_a_toast", API, CALL, CONFIG, {"method": "answer_callback_query", "callback_query_id": "cq-1", "text": "Saved"}, ok(True))


def edit(message_id: Any, markup: Any = None) -> dict[str, Any]:
    return {"method": "edit_message_text", "chat_id": CHAT, "message_id": message_id, "text": "Done", "reply_markup": markup}


case("edit_message_text", API, CALL, CONFIG, edit(42), message())
case("edit_message_text_of_a_text_id", API, CALL, CONFIG, edit("42", {"inline_keyboard": []}), message())
case("edit_message_text_answered_true", API, CALL, CONFIG, edit(42), ok(True))
case(
    "edit_message_reply_markup",
    API,
    CALL,
    CONFIG,
    {"method": "edit_message_reply_markup", "chat_id": CHAT, "message_id": 42, "reply_markup": {"inline_keyboard": [[{"text": "x", "callback_data": "x"}]]}},
    message(),
)

FILES = "files"
case("get_file", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, ok({"file_id": "AgAD", "file_path": "voice/file_1.oga"}))
case("get_file_without_a_path", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, ok({"file_id": "AgAD"}))
case("get_file_with_an_empty_path", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, ok({"file_path": ""}))
case("get_file_refused", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, refused(400, telegram_error(400, "Bad Request: file is too big")))
case("get_file_ok_false", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, answer(telegram_error()))
case("get_file_of_no_json", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, page("<html/>", 200))
case("get_file_unanswered", FILES, CALL, CONFIG, {"method": "get_file", "file_id": "AgAD"}, REFUSED)
case(
    "download_file",
    FILES,
    CALL,
    CONFIG,
    {"method": "download_file", "file_path": "voice/file_1.oga"},
    Reply(status=200, headers={"content-type": "audio/ogg"}, text="OggS-bytes"),
)
case("download_file_missing", FILES, CALL, CONFIG, {"method": "download_file", "file_path": "x"}, page("Not Found", 404))
case("download_file_unanswered", FILES, CALL, CONFIG, {"method": "download_file", "file_path": "x"}, TIMED_OUT)

# -- A configuration --------------------------------------------------------------------

CONFIGURATION = "configuration"
case("a_server_over_plain_http", CONFIGURATION, CALL, {**CONFIG, "api_base_url": "http://api.example.com"}, send())
case("a_local_server", CONFIGURATION, CALL, {**CONFIG, "api_base_url": "http://127.0.0.1:8081/"}, send(), message())
case("no_token", CONFIGURATION, CALL, {"webhook_secret": "s"}, send())
