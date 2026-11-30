"""The inbound cases ``generate_telegram_cases.py`` runs on RoomKit's
Python Telegram readers, drawn from its tests:

- ``CASES``: what ``parse_telegram_webhook(payload, channel_id)`` makes of
  an Update (the messages, each as its JSON dump);
- ``READERS``: what ``parse_telegram_message``, ``parse_telegram_update``,
  ``parse_telegram_callback``, ``entity_text`` and ``mentions_bot`` give
  of their arguments;
- ``SIGNATURES``: what ``verify_signature(payload, signature)`` decides of
  a webhook's secret token.
"""

from __future__ import annotations

from typing import Any

from wire_capture import KEY, Case, registrar

CASES: list[Case] = []
case = registrar(CASES)

CHANNEL = "telegram-main"
CHAT = {"id": -100777, "type": "supergroup", "title": "Ops"}
FROM = {"id": 1001, "is_bot": False, "first_name": "Ada", "username": "ada"}


def update(message: Any, **more: Any) -> dict[str, Any]:
    return {"update_id": 9001, "message": message, **more}


def msg(**fields: Any) -> dict[str, Any]:
    return {"message_id": 55, "date": 1700000000, "chat": CHAT, "from": FROM, **fields}


def inbound(name: str, payload: Any) -> None:
    case(name, "inbound", "parse_telegram_webhook", {}, {"payload": payload, "channel_id": CHANNEL})


inbound("a_text", update(msg(text="Hello")))
inbound("a_text_beyond_ascii", update(msg(text="Café \U0001f600")))
inbound("an_empty_text", update(msg(text="")))
inbound("a_text_of_no_text", update(msg(text=7)))
inbound("a_null_text", update(msg(text=None)))
inbound("a_photo", update(msg(photo=[{"file_id": "s", "width": 90}, {"file_id": "L", "width": 800, "file_size": 1234}], caption="Look")))
inbound("an_empty_photo_list", update(msg(photo=[])))
inbound("a_voice", update(msg(voice={"file_id": "V1", "duration": 3, "mime_type": "audio/ogg", "file_size": 999})))
inbound("an_audio", update(msg(audio={"file_id": "A1", "duration": 120, "mime_type": "audio/mpeg", "file_name": "song.mp3"})))
inbound("a_video_note", update(msg(video_note={"file_id": "N1", "duration": 9})))
inbound("a_video", update(msg(video={"file_id": "VD", "mime_type": "video/mp4"}, caption="clip")))
inbound("a_document", update(msg(document={"file_id": "D1", "file_name": "a.pdf", "mime_type": "application/pdf"})))
inbound("a_media_without_a_file_id", update(msg(voice={"duration": 3})))
inbound("a_media_with_an_empty_file_id", update(msg(document={"file_id": ""})))
inbound("a_media_that_is_no_object", update(msg(voice="V1")))
inbound("a_caption_of_no_text", update(msg(voice={"file_id": "V1"}, caption=5)))
inbound("a_media_and_a_location", update(msg(voice={"duration": 1}, location={"latitude": 1, "longitude": 2})))
inbound("a_location", update(msg(location={"latitude": 45.5, "longitude": -73.6})))
inbound("a_location_of_integers", update(msg(location={"latitude": 45, "longitude": -73})))
inbound("a_location_out_of_bounds", update(msg(location={"latitude": 91, "longitude": 0})))
inbound("a_location_of_booleans", update(msg(location={"latitude": True, "longitude": 0})))
inbound("a_location_of_no_object", update(msg(location=[1, 2])))
inbound("a_sticker", update(msg(sticker={"file_id": "S"})))
inbound("an_edited_message", {"update_id": 1, "edited_message": msg(text="edit")})
inbound("a_callback_query", {"update_id": 1, "callback_query": {"id": "cq", "data": "x"}})
inbound("a_message_of_no_object", update("text"))
inbound("no_chat", update({"message_id": 55, "text": "hi", "from": FROM}))
inbound("no_message_id", update({"chat": CHAT, "text": "hi"}))
inbound("a_chat_of_text_id", update(msg(chat={"id": "-100777"}, text="hi")))
inbound("no_sender", update({"message_id": 55, "chat": CHAT, "text": "hi"}))
inbound("a_reply_and_an_album", update(msg(text="hi", reply_to_message={"message_id": 54}, media_group_id="g1")))
inbound("entities_and_caption_entities", update(msg(text="/start", entities=[{"type": "bot_command", "offset": 0, "length": 6}, "junk"])))
inbound("a_date_of_text", update(msg(text="hi", date="today")))
inbound("no_date", update({"message_id": 55, "chat": CHAT, "text": "hi"}))
inbound("a_payload_of_no_message", {"update_id": 1})

# -- The other readers -------------------------------------------------------------

READERS: list[Case] = []
reader = registrar(READERS)


def read(name: str, function: str, **arguments: Any) -> None:
    reader(name, "readers", function, {}, arguments)


read("message_a_text", "parse_telegram_message", msg=msg(text="Hi", entities=[{"type": "bold", "offset": 0, "length": 2}]))
read("message_a_caption", "parse_telegram_message", msg=msg(photo=[{"file_id": "P"}], caption="c", caption_entities=[{"type": "italic", "offset": 0, "length": 1}]))
read("message_entities_of_no_list", "parse_telegram_message", msg=msg(text="Hi", entities={"type": "bold"}))
read("message_empty_entities_then_caption", "parse_telegram_message", msg=msg(text="Hi", entities=[], caption_entities=[{"type": "code", "offset": 0, "length": 1}]))
read("message_a_reply_of_text_id", "parse_telegram_message", msg=msg(text="Hi", reply_to_message={"message_id": "54"}))
read("message_a_reply_of_null_id", "parse_telegram_message", msg=msg(text="Hi", reply_to_message={"message_id": None}))
read("message_no_object", "parse_telegram_message", msg=[1])
read("message_nothing_understood", "parse_telegram_message", msg=msg(poll={"id": "p"}))
read("message_from_of_no_object", "parse_telegram_message", msg=msg(text="x", **{"from": "ada"}))
read("message_album_of_number", "parse_telegram_message", msg=msg(text="x", media_group_id=12))

read("update_a_message", "parse_telegram_update", payload={"update_id": 1, "message": {"text": "a"}})
read("update_an_edit", "parse_telegram_update", payload={"update_id": 1, "edited_message": {"text": "b"}})
read("update_a_callback", "parse_telegram_update", payload={"update_id": 1, "callback_query": {"id": "cq", "data": "d", "from": FROM, "message": {"message_id": 3, "chat": CHAT, "text": "Pick"}}})
read("update_message_and_callback", "parse_telegram_update", payload={"message": {"text": "a"}, "callback_query": {"id": "x"}})
read("update_message_of_no_object", "parse_telegram_update", payload={"message": "a", "edited_message": {"text": "b"}})
read("update_a_channel_post", "parse_telegram_update", payload={"update_id": 1, "channel_post": {"text": "c"}})
read("update_no_object", "parse_telegram_update", payload=[1])

read("callback_whole", "parse_telegram_callback", cq={"id": "cq", "data": "d", "from": FROM, "message": {"message_id": 3, "chat": CHAT, "text": "Pick"}})
read("callback_inline", "parse_telegram_callback", cq={"id": "cq", "data": "d", "from": FROM})
read("callback_falsy_members", "parse_telegram_callback", cq={"id": 0, "data": None, "from": {"id": 0}, "message": {"message_id": True, "chat": {"id": 0}, "text": 5}})
read("callback_numbers", "parse_telegram_callback", cq={"id": 77, "data": 1.5, "from": {"id": 9}, "message": {"message_id": 3.0, "chat": {"id": None}}})

EMOJI_TEXT = "\U0001f600 @demo_bot hi"
read("entity_text_ascii", "entity_text", text="hello world", entity={"offset": 6, "length": 5})
read("entity_text_after_an_emoji", "entity_text", text=EMOJI_TEXT, entity={"offset": 3, "length": 9})
read("entity_text_half_a_pair", "entity_text", text=EMOJI_TEXT, entity={"offset": 1, "length": 3})
read("entity_text_past_the_end", "entity_text", text="abc", entity={"offset": 2, "length": 10})
read("entity_text_negative", "entity_text", text="abc", entity={"offset": -1, "length": 2})
read("entity_text_booleans", "entity_text", text="abc", entity={"offset": True, "length": 1})
read("entity_text_missing", "entity_text", text="abc", entity={})
read("entity_text_floats", "entity_text", text="abc", entity={"offset": 0.0, "length": 1})


def mention(name: str, message: dict[str, Any], username: Any = "demo_bot", bot_id: Any = 123) -> None:
    read(name, "mentions_bot", msg=message, bot_username=username, bot_id=bot_id)


mention("mentions_nothing_given", {"text": "@demo_bot hi"}, None, None)
mention("mentions_a_reply_to_the_bot", {"text": "yes", "reply_to_message": {"from": {"id": 123}}})
mention("mentions_a_reply_to_someone", {"text": "yes", "reply_to_message": {"from": {"id": 9}}})
mention("mentions_a_reply_id_of_true", {"text": "yes", "reply_to_message": {"from": {"id": True}}}, None, 1)
mention("mentions_a_reply_id_of_float", {"text": "yes", "reply_to_message": {"from": {"id": 123.0}}}, None, 123)
mention("mentions_a_bare_command", {"text": "/start", "entities": [{"type": "bot_command", "offset": 0, "length": 6}]})
mention("mentions_a_command_for_the_bot", {"text": "/start@Demo_Bot", "entities": [{"type": "bot_command", "offset": 0, "length": 15}]})
mention("mentions_a_command_for_another", {"text": "/start@other_bot", "entities": [{"type": "bot_command", "offset": 0, "length": 16}]})
mention("mentions_a_command_of_no_length", {"text": "/start", "entities": [{"type": "bot_command", "offset": 0, "length": 0}]})
mention("mentions_a_mention", {"text": "hi @DEMO_BOT", "entities": [{"type": "mention", "offset": 3, "length": 9}]})
mention("mentions_a_mention_of_another", {"text": "hi @other", "entities": [{"type": "mention", "offset": 3, "length": 6}]}, "@demo_bot")
mention("mentions_a_text_mention", {"text": "hi Bot", "entities": [{"type": "text_mention", "offset": 3, "length": 3, "user": {"id": 123}}]})
mention("mentions_plain_text", {"text": "ask @demo_bot please"})
mention("mentions_plain_text_cased", {"text": "ask @Demo_BOT."})
mention("mentions_a_longer_handle", {"text": "ask @demo_bot_extra"})
mention("mentions_inside_an_address", {"text": "mail me at x@demo_bot"})
mention("mentions_in_a_caption", {"caption": "pic for @demo_bot", "photo": []})
mention("mentions_caption_entities", {"caption": "/help", "caption_entities": [{"type": "bot_command", "offset": 0, "length": 5}]})
mention("mentions_username_with_at", {"text": "@demo_bot"}, "@demo_bot", None)
mention("mentions_username_of_at_alone", {"text": "/x@", "entities": [{"type": "bot_command", "offset": 0, "length": 3}]}, "@", None)
mention("mentions_long_s", {"text": "hi @demo_botſ"}, "demo_bot", None)
mention("mentions_sharp_s", {"text": "/go@STRASSE", "entities": [{"type": "bot_command", "offset": 0, "length": 11}]}, "straße", None)
mention("mentions_entity_junk", {"text": "hi", "entities": ["x", {"type": 5}]})

# -- The secret-token check ---------------------------------------------------------

SIGNATURES: list[Case] = []
signature = registrar(SIGNATURES)
SECRET = {"bot_token": KEY, "webhook_secret": "placeholder-not-a-secret"}


def checked(name: str, config: dict[str, Any], token: str, payload: str = "{}") -> None:
    signature(name, "signature", "verify_signature", config, {"payload": {"text": payload}, "signature": token})


checked("the_token", SECRET, "placeholder-not-a-secret")
checked("another_token", SECRET, "placeholder-not-a-secreT")
checked("an_empty_token", SECRET, "")
checked("a_longer_token", SECRET, "placeholder-not-a-secret-and-more")
checked("no_secret", {"bot_token": KEY}, "anything")
checked("an_empty_secret", {"bot_token": KEY, "webhook_secret": ""}, "")
checked("a_token_beyond_ascii", SECRET, "placeholder-not-a-secrét")
checked("a_secret_beyond_ascii", {"bot_token": KEY, "webhook_secret": "sécret"}, "secret")
checked("the_body_is_not_read", SECRET, "placeholder-not-a-secret", "not json at all")
