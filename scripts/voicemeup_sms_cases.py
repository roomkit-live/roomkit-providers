"""The send cases ``generate_voicemeup_sms_cases.py`` runs on RoomKit's Python
VoiceMeUp SMS provider: what it sends of a message to VoiceMeUp's API
(``POST /api/v1.1/json/queue_sms``, a form: the username and the auth token,
the numbers without their '+', the text, the first media URL), how it splits a
text of more than 1000 characters into several requests, what it reads of the
answer (``response_details``: its status, the queued message's hash, the
error's code and description), what it refuses before any request, and the
result it gives for a refusal or a failure of the transport.

A request is written as ``twilio_sms_cases`` writes one.
"""

from __future__ import annotations

from typing import Any

from sms_capture import (
    FROM,
    NOTHING_TO_SEND,
    composite,
    media,
    message,
    picture,
    pictures,
    rich,
    text,
)
from wire_capture import (
    KEY,
    LOST,
    REFUSED,
    RESET,
    SMS_SEND,
    TIMED_OUT,
    TIMEOUT,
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

CONFIG = {"username": "desk", "auth_token": KEY, "from_number": FROM}


def details(status: Any, *messages: Any, as_object: bool = False) -> dict[str, Any]:
    """VoiceMeUp's answer: its status and its messages, a list, or the one
    message itself where ``as_object``."""
    found: Any = messages[0] if as_object else list(messages)
    return {
        "response_details": {"response_status": status, "response_messages": {"message": found}}
    }


def queued(sms_hash: Any = "ce650cb8-1c2d-a751-d397-31b901ec4efd") -> Reply:
    """VoiceMeUp's answer to a message it queues."""
    return answer(details("success", {"code": "queued_sms_hash", "_content": sms_hash}))


def failed(code: Any = "invalid_destination", description: Any = "Invalid destination.") -> Reply:
    return answer(details("error", {"code": code, "_content": description}))


def words(count: int) -> str:
    """``count`` words of five characters, a space between two: ``6 * count
    - 1`` characters."""
    return " ".join(f"w{at:04d}" for at in range(count))


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, SMS_SEND, CONFIG, message(), queued())
case("a_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_="+15145550000"), queued())
case("an_empty_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_=""), queued())
case(
    "numbers_without_a_plus",
    SENT,
    SMS_SEND,
    {**CONFIG, "from_number": "15145551234"},
    message(to="15145559999"),
    queued(),
)
case(
    "numbers_of_several_pluses",
    SENT,
    SMS_SEND,
    CONFIG,
    message(to="++15145559999", from_="+++15145550000"),
    queued(),
)
case(
    "a_plus_after_a_space",
    SENT,
    SMS_SEND,
    CONFIG,
    message(to=" +15145559999"),
    queued(),
)
case("a_recipient_not_in_e164", SENT, SMS_SEND, CONFIG, message(to="514 555-9999"), queued())
case(
    "text_beyond_ascii",
    SENT,
    SMS_SEND,
    CONFIG,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    queued(),
)
case(
    "text_a_form_escapes",
    SENT,
    SMS_SEND,
    CONFIG,
    message(text("a+b=c & d%20e ~*'()!;/?:@$,#[]")),
    queued(),
)

BODY = "send body"
case("a_rich_message", BODY, SMS_SEND, CONFIG, message(rich("<p>Hi</p>", format="html")), queued())
case(
    "a_composite_of_texts",
    BODY,
    SMS_SEND,
    CONFIG,
    message(composite(text("Hello"), text("there"))),
    queued(),
)
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", SMS_SEND, CONFIG, message(content))

# -- Media -----------------------------------------------------------------------------

MEDIA = "send media"
case("a_picture", MEDIA, SMS_SEND, CONFIG, message(media(picture(0))), queued())
case(
    "a_picture_and_its_caption",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(media(picture(0), caption="Here it is.")),
    queued(),
)
case("a_text_and_two_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(2, "Look:")), queued())
case(
    "a_picture_and_a_caption_of_1500_characters",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(media(picture(0), caption=words(250) + "!")),
    queued(),
)

# -- A text split into several requests ---------------------------------------------------

SPLIT = "send split"
case("a_text_of_1000_characters", SPLIT, SMS_SEND, CONFIG, message(text("x" * 1000)), queued())
case(
    "a_text_of_1001_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(words(166) + " abcde")),
    queued(),
    queued(),
)
case(
    "a_text_of_2500_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(words(416) + " abcd")),
    queued("h-1"),
    queued("h-2"),
    queued("h-3"),
)
case(
    "a_word_of_1500_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("x" * 1500)),
    queued(),
    queued(),
)
case(
    "a_text_of_1001_emoji",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("📦" * 1001)),
    queued(),
    queued(),
)
case(
    "lines_over_1000_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("\n".join(f"Line {at:03d}:\tdone." for at in range(70)))),
    queued(),
    queued(),
)
case(
    "runs_of_spaces_over_1000_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("  ".join(f"w{at:04d}" for at in range(150)) + "   end  ")),
    queued(),
    queued(),
)
case(
    "spaces_alone_over_1000_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(" " * 1001)),
    queued(),
    queued(),
)
# Each part keeps its 1000 characters up to the last line break, else up to
# its last ASCII white space, that leaves it at least 500 (counted in
# characters), else all: joined, the parts are the text (RMK-2405).
case(
    "a_paragraph_break_at_a_cut",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 990 + "\n\n" + "b" * 400)),
    queued(),
    queued(),
)
case(
    "a_line_break_at_half_a_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 499 + "\n" + "b " * 400)),
    queued(),
    queued(),
)
case(
    "a_line_break_early_in_a_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("Hi,\n" + "word " * 300)),
    queued(),
    queued(),
)
case(
    "a_tab_at_a_cut",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 998 + "\t" + "b" * 400)),
    queued(),
    queued(),
)
case(
    "line_breaks_of_crlf_over_1000_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("\r\n".join(f"Line {at:03d}: done." for at in range(70)))),
    queued(),
    queued(),
)
case(
    "a_space_at_half_a_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 499 + " " + "b" * 700)),
    queued(),
    queued(),
)
case(
    "words_over_1000_characters",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("word " * 300)),
    queued(),
    queued(),
)
case(
    "a_carriage_return_at_a_cut",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 600 + "\r" + "a" * 600)),
    queued(),
    queued(),
)
case(
    "a_vertical_tab_at_a_cut",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 600 + "\x0b" + "a" * 600)),
    queued(),
    queued(),
)
case(
    "a_form_feed_at_a_cut",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 600 + "\x0c" + "a" * 600)),
    queued(),
    queued(),
)
case(
    "accents_before_a_line_break_past_half",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("\u00e9" * 450 + "\n" + "b " * 300)),
    queued(),
    queued(),
)
case(
    "a_line_break_at_half_before_accents",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 500 + "\n" + "\u00e9" * 600)),
    queued(),
    queued(),
)
case(
    "accents_before_a_line_break_under_half",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("\u00e9" * 300 + "\n" + "b " * 400)),
    queued(),
    queued(),
)
# Where neither the last line break nor the last white space leaves half a
# part, or the only space is no ASCII white space, the part is cut at 1000
# characters: no part is kept short (RMK-2405).
case(
    "a_space_early_in_a_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("Hi " + "https://example.com/r?t=" + "q" * 1300)),
    queued(),
    queued(),
)
case(
    "a_line_break_alone_at_the_start",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("\n" + "a" * 1500)),
    queued(),
    queued(),
)
case(
    "a_no_break_space_in_a_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text("a" * 600 + "\u00a0" + "a" * 600)),
    queued(),
    queued(),
)
case(
    "a_refusal_of_the_second_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(words(416) + " abcd")),
    queued("h-1"),
    failed("daily_limit_reached", "Daily limit reached."),
)
case(
    "a_timeout_on_the_second_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(words(416) + " abcd")),
    queued("h-1"),
    TIMED_OUT,
)
case(
    "a_server_error_on_the_last_part",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(words(416) + " abcd")),
    queued("h-1"),
    queued("h-2"),
    page("oops", 500, "text/plain"),
)
case(
    "a_second_part_answered_with_no_json",
    SPLIT,
    SMS_SEND,
    CONFIG,
    message(text(words(250))),
    queued("h-1"),
    page("OK", 200, "text/plain"),
)

# -- What VoiceMeUp answers --------------------------------------------------------------

case(
    "a_message_that_is_an_object",
    SENT,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("success", {"code": "queued_sms_hash", "_content": "h-1"}, as_object=True)),
)
case(
    "the_hash_after_other_messages",
    SENT,
    SMS_SEND,
    CONFIG,
    message(),
    answer(
        details(
            "success",
            {"code": "credits_left", "_content": "42"},
            {"code": "queued_sms_hash", "_content": "h-2"},
            {"code": "queued_sms_hash", "_content": "h-3"},
        )
    ),
)
case(
    "a_success_without_a_hash",
    SENT,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("success", {"code": "credits_left", "_content": "42"})),
)
case("a_success_of_no_messages", SENT, SMS_SEND, CONFIG, message(), answer(details("success")))
case("a_hash_that_is_null", SENT, SMS_SEND, CONFIG, message(), queued(None))
case(
    "an_answer_without_a_status",
    SENT,
    SMS_SEND,
    CONFIG,
    message(),
    answer({"response_details": {"response_messages": {"message": []}}}),
)
case("an_empty_object", SENT, SMS_SEND, CONFIG, message(), answer({}))
case(
    "a_status_in_capitals",
    SENT,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("ERROR", {"code": "invalid_destination", "_content": "Invalid."})),
)

REFUSAL = "send refusal"
case("an_error", REFUSAL, SMS_SEND, CONFIG, message(), failed())
case(
    "an_error_that_is_an_object",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("error", {"code": "permission_refused", "_content": "No."}, as_object=True)),
)
case("an_error_of_no_messages", REFUSAL, SMS_SEND, CONFIG, message(), answer(details("error")))
case(
    "an_error_without_a_description",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("error", {"code": "duplicate_entry"})),
)
case(
    "an_error_without_a_code",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("error", {"_content": "Something failed."})),
)
case(
    "an_error_that_repeats_the_key",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    failed("invalid_credentials", f"Token {KEY} refused for desk."),
)

FAILS = "send fails"
case("a_hash_that_is_no_text", FAILS, SMS_SEND, CONFIG, message(), queued(42))
case("an_error_code_that_is_no_text", FAILS, SMS_SEND, CONFIG, message(), failed(500))
case(
    "details_that_are_null",
    FAILS,
    SMS_SEND,
    CONFIG,
    message(),
    answer({"response_details": None}),
)
case(
    "messages_that_are_no_objects",
    FAILS,
    SMS_SEND,
    CONFIG,
    message(),
    answer(details("success", "queued")),
)
case("an_answer_that_is_a_list", FAILS, SMS_SEND, CONFIG, message(), answer([]))
case(
    "an_answer_that_is_no_json",
    FAILS,
    SMS_SEND,
    CONFIG,
    message(),
    page("<html>OK</html>", 200, "text/html"),
)

STATUS = "send status"
case(
    "a_bad_request",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    Reply(
        status=400,
        headers={"content-type": "application/json"},
        text='{"response_details": {"response_status": "error"}}',
    ),
)
case(
    "an_unknown_user", STATUS, SMS_SEND, CONFIG, message(), page("Unauthorized", 401, "text/plain")
)
case(
    "a_forbidden_sender", STATUS, SMS_SEND, CONFIG, message(), page("Forbidden", 403, "text/plain")
)
case(
    "an_unknown_resource", STATUS, SMS_SEND, CONFIG, message(), page("Not Found", 404, "text/plain")
)
case("too_many_requests", STATUS, SMS_SEND, CONFIG, message(), page("Slow down", 429, "text/plain"))
case("a_server_error", STATUS, SMS_SEND, CONFIG, message(), page("<html>oops</html>", 500))

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, SMS_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, SMS_SEND, CONFIG, message(), TIMED_OUT)
case("reset", FAILED, SMS_SEND, CONFIG, message(), Reply(failure=RESET))
case("lost_midway", FAILED, SMS_SEND, CONFIG, message(), half(details("success"), LOST))
case("timed_out_midway", FAILED, SMS_SEND, CONFIG, message(), half(details("success"), TIMEOUT))

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "the_sandbox",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "environment": "sandbox"},
    message(),
    queued(),
)
case(
    "another_environment",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "environment": "staging"},
    message(),
    queued(),
)
case(
    "the_sandbox_in_capitals",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "environment": "Sandbox"},
    message(),
    queued(),
)
case(
    "another_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://sms.example.com"},
    message(),
    queued(),
)
case(
    "another_host_and_the_sandbox",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "environment": "sandbox", "api_base_url": "https://sms.example.com/base/"},
    message(),
    queued(),
)
case(
    "a_local_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://127.0.0.1:8099"},
    message(),
    queued(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    queued(),
)
REFUSED_CONFIG = "refused config"
case(
    "a_host_over_http_elsewhere",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://sms.example.com"},
    message(),
)
case(
    "a_host_with_credentials",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://user:secret@sms.example.com"},
    message(),
)
case(
    "a_host_without_a_scheme",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "sms.example.com"},
    message(),
)

annotate(
    CASES,
    "questioned",
    {
        "a_refusal_of_the_second_part": (
            "A difference to decide: a part refused after others were queued gives the "
            "refusal alone; the parts already sent are not said."
        ),
        "a_picture_and_a_caption_of_1500_characters": (
            "A difference to decide: a caption is sent whole with its picture, where a text "
            "alone is split at 1000 characters."
        ),
        "a_text_and_two_pictures": (
            "A difference to decide: only the first picture is sent; the others are dropped "
            "with no word."
        ),
        "an_empty_object": (
            "A possible defect: an answer that says nothing of its status reads as a message "
            "sent: only a status of exactly 'error' is a refusal."
        ),
        "an_error_that_repeats_the_key": (
            "A possible defect: an error's description is copied into the result's metadata "
            "as VoiceMeUp wrote it, the auth token included."
        ),
        "a_hash_that_is_no_text": (
            "A possible defect: a hash that is a number raises pydantic's ValidationError out "
            "of send, where every other failure is a result."
        ),
        "details_that_are_null": (
            "A possible defect: response_details of null raises AttributeError out of send, "
            "after the measure is written."
        ),
        "an_answer_that_is_no_json": (
            "A possible defect: a 2xx answer that is no JSON raises JSONDecodeError out of "
            "send, where every other failure is a result."
        ),
    },
)
