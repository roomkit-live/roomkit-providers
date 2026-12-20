"""The cases ``generate_meta_image_cases.py`` runs on RoomKit's Python Meta image
provider: what it sends of a request to Meta's images API (a generation
through the SDK's ``images.generate``, Meta's own fields as its extra body; an
edit as JSON to ``/images/edits``: the prompt, the count, the size, the tools
the generator may use, the reasoning strength, the moderation and the format,
from the configuration and the call's options, the references as
``images``), how it reads an answer (its images, their media types read off
their bytes, the usage on the first), what it refuses before any request, and
what it raises for a failure.

A request is written as ``openai_image_cases`` writes one.
"""

from __future__ import annotations

import base64
import json

from openai_image_cases import JPEG, PNG, asked, part
from wire_capture import (
    IMAGE_GENERATE,
    IMAGE_WITH_OPTIONS,
    KEY,
    LOST,
    REFUSED,
    TIMEOUT,
    Case,
    Reply,
    answer,
    half,
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

# The configured model is the default one, Muse Image.
CONFIG = {"api_key": KEY}
TOOLS = {**CONFIG, "tools": ["web_search", "shell"]}
DEFAULTS = {**CONFIG, "reasoning_strength": "high", "moderation": "low", "output_format": "png"}
# A model the catalogue does not know: its capabilities are unknown.
UNKNOWN = {**CONFIG, "model": "muse-image-unknown"}
ELSEWHERE = {**CONFIG, "base_url": "https://gateway.example/meta/v1/"}

USAGE = {
    "input_tokens": 40,
    "input_tokens_details": {"text_tokens": 12, "image_tokens": 28},
    "output_tokens": 4160,
    "total_tokens": 4200,
}

# A WebP head: what Muse Image draws unless told otherwise.
WEBP = base64.b64encode(b"RIFF\x24\x00\x00\x00WEBPVP8 the rest of a webp").decode()
# Bytes no image format starts with.
UNKNOWN_BYTES = base64.b64encode(b"not an image of any format").decode()


def image(data: str | None = WEBP, **fields: object) -> dict:
    found: dict = {} if data is None else {"b64_json": data}
    return {**found, **fields}


def drawn(*images: dict, usage: object = USAGE) -> dict:
    """An answer of Meta's images API: one image unless given."""
    body: dict = {"created": 1767225600, "data": list(images) or [image()]}
    if usage is not None:
        body["usage"] = usage
    return body


def refused(status: int, message: str) -> Reply:
    """A refusal, its body as text: both fakes serve the same bytes."""
    body = json.dumps({"error": {"message": message, "type": "invalid_request_error", "code": None}})
    return Reply(status=status, headers={"content-type": "application/json"}, text=body)


def edited(prompt: str = "make it blue", **given: object) -> dict:
    """A request with one reference image unless given: an edit."""
    return asked(prompt, **{"reference_images": [part()], **given})


# -- A generation ----------------------------------------------------------------------

case("one_image", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn()))
case("configured_tools", "generate answer options", IMAGE_GENERATE, TOOLS, asked(), answer(drawn()))
case("the_configuration_s_defaults", "generate answer options", IMAGE_GENERATE, DEFAULTS, asked(), answer(drawn()))
case("another_endpoint", "generate answer", IMAGE_GENERATE, ELSEWHERE, asked(), answer(drawn()))
case(
    "three_images",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(n=3),
    answer(drawn(image(), image(JPEG), image(PNG, revised_prompt="a paper fox"))),
)
case(
    "ten_images",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(n=10),
    answer(drawn(*(image() for _ in range(10)))),
)
case("eleven_images", "refused", IMAGE_GENERATE, CONFIG, asked(n=11))
case("no_image", "refused", IMAGE_GENERATE, CONFIG, asked(n=0))
case("no_image_of_an_unknown_model", "refused", IMAGE_GENERATE, UNKNOWN, asked(n=0))
case("an_unknown_model", "generate answer", IMAGE_GENERATE, UNKNOWN, asked(), answer(drawn()))

# -- A size ----------------------------------------------------------------------------

case("a_size", "generate answer size", IMAGE_GENERATE, CONFIG, asked(size="1536x1024"), answer(drawn()))
case(
    "a_size_written_loosely",
    "generate answer size",
    IMAGE_GENERATE,
    CONFIG,
    asked(size=" 1024X1536 "),
    answer(drawn()),
)
case("an_automatic_size", "generate answer size", IMAGE_GENERATE, CONFIG, asked(size="auto"), answer(drawn()))
case(
    "an_automatic_size_written_loosely",
    "generate answer size",
    IMAGE_GENERATE,
    CONFIG,
    asked(size=" AUTO "),
    answer(drawn()),
)
case("a_size_that_is_no_size", "refused size", IMAGE_GENERATE, CONFIG, asked(size="large"))
case("a_size_of_no_pixels", "refused size", IMAGE_GENERATE, CONFIG, asked(size="0x1024"))
case("an_edit_at_a_size", "edit answer size", IMAGE_GENERATE, CONFIG, edited(size="1024x1024"), answer(drawn()))

# -- The controls of the image surface -------------------------------------------------

case(
    "a_format_over_the_configured_one",
    "generate answer options",
    IMAGE_WITH_OPTIONS,
    DEFAULTS,
    asked(options={"output_format": "jpeg"}),
    answer(drawn(image(JPEG))),
)
case(
    "a_moderation",
    "generate answer options",
    IMAGE_WITH_OPTIONS,
    CONFIG,
    asked(options={"moderation": "auto"}),
    answer(drawn()),
)
case(
    "a_moderation_over_the_configured_one",
    "generate answer options",
    IMAGE_WITH_OPTIONS,
    DEFAULTS,
    asked(options={"moderation": "auto"}),
    answer(drawn()),
)
case(
    "a_minimal_thinking_level",
    "generate answer options",
    IMAGE_WITH_OPTIONS,
    DEFAULTS,
    asked(options={"thinking_level": "minimal"}),
    answer(drawn()),
)
case(
    "a_high_thinking_level",
    "generate answer options",
    IMAGE_WITH_OPTIONS,
    CONFIG,
    asked(options={"thinking_level": "high"}),
    answer(drawn()),
)
case(
    "a_thinking_level_muse_image_does_not_take",
    "refused options",
    IMAGE_WITH_OPTIONS,
    CONFIG,
    asked(options={"thinking_level": "medium"}),
)
case(
    "searches_beside_the_configured_tools",
    "generate answer options",
    IMAGE_WITH_OPTIONS,
    TOOLS,
    asked(options={"search_types": ["image_search", "web_search"]}),
    answer(drawn()),
)
case(
    "a_control_of_another_model",
    "refused options",
    IMAGE_WITH_OPTIONS,
    CONFIG,
    asked(options={"quality": "high"}),
)
case(
    "two_controls_of_other_models",
    "refused options",
    IMAGE_WITH_OPTIONS,
    CONFIG,
    asked(options={"quality": "high", "background": "opaque"}),
)
case(
    "controls_of_an_unknown_model",
    "refused options",
    IMAGE_WITH_OPTIONS,
    UNKNOWN,
    asked(options={"output_format": "png"}),
)
case(
    "empty_controls_of_an_unknown_model",
    "generate answer",
    IMAGE_WITH_OPTIONS,
    UNKNOWN,
    asked(options={}),
    answer(drawn()),
)
case("a_mask", "refused", IMAGE_WITH_OPTIONS, CONFIG, edited(mask=part()))
case("a_progress_callback", "refused progress", IMAGE_WITH_OPTIONS, CONFIG, asked(progress="record"))
case("with_options_and_none_given", "generate answer", IMAGE_WITH_OPTIONS, CONFIG, asked(), answer(drawn()))
case(
    "an_edit_with_its_controls",
    "edit answer options",
    IMAGE_WITH_OPTIONS,
    TOOLS,
    edited(options={"thinking_level": "high", "search_types": ["image_search"], "output_format": "webp"}),
    answer(drawn()),
)

# -- What an answer says ---------------------------------------------------------------

case("a_png", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(PNG))))
case(
    "a_declared_type_is_not_read",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(image(JPEG, mime_type="image/png"))),
)
case(
    "bytes_of_no_format",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(image(UNKNOWN_BYTES))),
)
case("a_revised_prompt", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(revised_prompt="a paper fox"))))
case("no_usage_said", "generate answer usage", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(usage=None)))
case(
    "a_usage_of_totals_alone",
    "generate answer usage",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(usage={"input_tokens": 40, "output_tokens": 4160})),
)
case(
    "a_usage_without_the_text_s_share",
    "generate answer usage",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(usage={"input_tokens": 40, "input_tokens_details": {"image_tokens": 28}, "output_tokens": 4160})),
)
case(
    "a_usage_without_the_image_s_share",
    "generate answer usage",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(usage={"input_tokens": 40, "input_tokens_details": {"text_tokens": 12}, "output_tokens": 4160})),
)
case(
    "a_usage_written_as_fractions",
    "generate answer usage",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(usage={"input_tokens": 40.7, "output_tokens": 4160.2})),
)
case("no_image_answered", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer({"created": 1, "data": []}))
case("images_answered_as_null", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer({"created": 1, "data": None}))
case("fewer_images_than_asked", "failure answer", IMAGE_GENERATE, CONFIG, asked(n=2), answer(drawn()))
case("more_images_than_asked", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(), image())))
case(
    "an_image_as_a_url",
    "failure answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(image(None, url="https://example.com/fox.webp"))),
)
case("an_image_of_no_bytes", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(""))))
case("an_answer_that_is_no_object", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer([1, 2]))
case(
    "an_answer_that_is_no_json",
    "failure answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    Reply(status=200, headers={"content-type": "application/json"}, text="not json"),
)

# -- An edit ---------------------------------------------------------------------------

case("an_edit_of_one_reference", "edit answer", IMAGE_GENERATE, CONFIG, edited(), answer(drawn()))
case(
    "an_edit_of_two_references",
    "edit answer",
    IMAGE_GENERATE,
    DEFAULTS,
    edited(reference_images=[part(), part(JPEG, "image/jpeg")]),
    answer(drawn()),
)
case(
    "a_reference_of_wrapped_base64",
    "edit answer",
    IMAGE_GENERATE,
    CONFIG,
    edited(reference_images=[part(PNG[:20] + "\n" + PNG[20:])]),
    answer(drawn()),
)
case(
    "a_remote_reference",
    "edit answer",
    IMAGE_GENERATE,
    CONFIG,
    edited(reference_images=[{"url": "https://example.com/fox.png", "mime_type": None}]),
    answer(drawn()),
)
case(
    "a_reference_that_is_no_base64",
    "refused",
    IMAGE_GENERATE,
    CONFIG,
    edited(reference_images=[part(), part("not*base64")]),
)
case("seventeen_references", "refused", IMAGE_GENERATE, CONFIG, edited(reference_images=[part()] * 17))
case(
    "sixteen_references",
    "edit answer",
    IMAGE_GENERATE,
    CONFIG,
    edited(reference_images=[part()] * 16),
    answer(drawn()),
)

# -- A failure -------------------------------------------------------------------------

for status in (400, 408, 409, 429, 500, 503):
    case(
        f"refused_with_{status}",
        "failure status",
        IMAGE_GENERATE,
        CONFIG,
        asked(),
        refused(status, "The prompt was refused."),
    )
case("a_refusal_in_text", "failure status", IMAGE_GENERATE, CONFIG, asked(), page("Bad gateway", 502, "text/plain"))
case("a_refusal_with_no_body", "failure status", IMAGE_GENERATE, CONFIG, asked(), page("", 500, "text/plain"))
case("an_edit_refused", "failure status", IMAGE_GENERATE, CONFIG, edited(), refused(422, "The reference is too large."))
case("never_connected", "failure transport", IMAGE_GENERATE, CONFIG, asked(), REFUSED)
case("lost_once_sent", "failure transport", IMAGE_GENERATE, CONFIG, asked(), half(drawn(), LOST))
case("timed_out_once_sent", "failure transport", IMAGE_GENERATE, CONFIG, asked(), half(drawn(), TIMEOUT))
