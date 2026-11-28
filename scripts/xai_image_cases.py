"""The cases ``generate_xai_image_cases.py`` runs on RoomKit's Python xAI image
provider: what it sends of a request to xAI's images API (a generation through
the SDK's ``images.generate``, an edit as JSON to ``/images/edits``: the prompt,
the count, the size as an aspect ratio and a resolution tier, the
configuration's controls, the references as ``image`` or ``images``), how it
reads an answer (its images, their media types, the usage on the first), what
it refuses before any request, and what it raises for a failure.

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
    annotate,
    answer,
    half,
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

# The configured model is the default one, which edits.
CONFIG = {"api_key": KEY}
# The catalogue's model that takes no reference images.
NO_EDIT = {**CONFIG, "model": "grok-imagine-image"}
# A model the catalogue does not know, newer than it.
UNKNOWN = {**CONFIG, "model": "grok-imagine-image-3"}
TIERED = {**CONFIG, "resolution": "2k"}
QUALITY = {**CONFIG, "quality": "low"}
ELSEWHERE = {**CONFIG, "base_url": "https://gateway.example/xai/v1/"}
# An endpoint whose URL names a user: the client sends it as basic
# authentication, in place of the key.
SIGNED_IN = {**CONFIG, "base_url": "https://user:secret@gateway.example/xai/v1"}

USAGE = {"input_tokens": 12, "output_tokens": 4160, "total_tokens": 4172, "cost_in_usd_ticks": 700000000}

# Bytes no image format starts with.
UNKNOWN_BYTES = base64.b64encode(b"not an image of any format").decode()


def image(data: str | None = PNG, mime_type: str | None = "image/png", **fields: object) -> dict:
    found: dict = {}
    if data is not None:
        found["b64_json"] = data
    if mime_type is not None:
        found["mime_type"] = mime_type
    return {**found, **fields}


def drawn(*images: dict, usage: object = USAGE) -> dict:
    """An answer of xAI's images API: one image unless given."""
    body: dict = {"data": list(images) or [image()]}
    if usage is not None:
        body["usage"] = usage
    return body


def refused(status: int, message: str) -> Reply:
    """A refusal, its body as text: both fakes serve the same bytes."""
    body = json.dumps({"code": "Client specified an invalid argument", "error": message})
    return Reply(status=status, headers={"content-type": "application/json"}, text=body)


def edited(prompt: str = "make it blue", **given: object) -> dict:
    """A request with one reference image unless given: an edit."""
    return asked(prompt, **{"reference_images": [part()], **given})


# -- A generation ----------------------------------------------------------------------

case("one_image", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn()))
case("a_configured_quality", "generate answer options", IMAGE_GENERATE, QUALITY, asked(), answer(drawn()))
case("another_endpoint", "generate answer", IMAGE_GENERATE, ELSEWHERE, asked(), answer(drawn()))
case("an_endpoint_with_user_information", "generate answer", IMAGE_GENERATE, SIGNED_IN, asked(), answer(drawn()))
case(
    "three_images",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(n=3),
    answer(drawn(image(), image(JPEG, "image/jpeg"), image(revised_prompt="a paper fox"))),
)
case(
    "eleven_images",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(n=11),
    answer(drawn(*(image() for _ in range(11)))),
)
case("no_image", "refused", IMAGE_GENERATE, CONFIG, asked(n=0))

# -- A size ----------------------------------------------------------------------------

# Python sends no request for these two: the SDK's images.generate takes no
# aspect_ratio and no resolution (QUESTIONED).
case("a_size", "generate size", IMAGE_GENERATE, CONFIG, asked(size="1024x768"))
case("a_configured_resolution", "generate size", IMAGE_GENERATE, TIERED, asked())
case("a_size_that_is_no_size", "refused size", IMAGE_GENERATE, CONFIG, asked(size="large"))
case("a_size_of_no_pixels", "refused size", IMAGE_GENERATE, CONFIG, asked(size="0x1024"))
case("a_ratio_xai_does_not_offer", "refused size", IMAGE_GENERATE, CONFIG, asked(size="1000x999"))
case("a_size_past_the_largest_tier", "refused size", IMAGE_GENERATE, CONFIG, asked(size="4096x4096"))
case("an_edit_at_a_size", "edit answer size", IMAGE_GENERATE, CONFIG, edited(size="1024x768"), answer(drawn()))
case(
    "an_edit_at_a_size_written_loosely",
    "edit answer size",
    IMAGE_GENERATE,
    CONFIG,
    edited(size=" 1536X1024 "),
    answer(drawn()),
)
case("an_edit_at_the_2k_tier", "edit answer size", IMAGE_GENERATE, CONFIG, edited(size="2048x2048"), answer(drawn()))
case(
    "an_edit_at_a_ratio_xai_spells_with_a_fraction",
    "edit answer size",
    IMAGE_GENERATE,
    CONFIG,
    edited(size="1300x600"),
    answer(drawn()),
)
case(
    "an_edit_at_the_fraction_in_portrait",
    "edit answer size",
    IMAGE_GENERATE,
    CONFIG,
    edited(size="600x1300"),
    answer(drawn()),
)
case("an_edit_at_the_configured_resolution", "edit answer size", IMAGE_GENERATE, TIERED, edited(), answer(drawn()))
case(
    "an_edit_where_a_size_wins_over_the_configured_resolution",
    "edit answer size",
    IMAGE_GENERATE,
    TIERED,
    edited(size="512x512"),
    answer(drawn()),
)

# -- What the controls of the image surface ask ----------------------------------------

case(
    "the_controls_of_another_entry",
    "refused options",
    IMAGE_WITH_OPTIONS,
    CONFIG,
    asked(options={"quality": "low"}),
)
case("a_mask", "refused", IMAGE_WITH_OPTIONS, CONFIG, edited(mask=part()))
case("a_progress_callback", "refused progress", IMAGE_WITH_OPTIONS, CONFIG, asked(progress="record"))
case("with_options_and_none_given", "generate answer", IMAGE_WITH_OPTIONS, CONFIG, asked(), answer(drawn()))

# -- What an answer says ---------------------------------------------------------------

case("a_declared_type", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(PNG, "image/webp"))))
case("an_undeclared_jpeg", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(JPEG, None))))
case(
    "undeclared_bytes_of_no_format",
    "generate answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(image(UNKNOWN_BYTES, None))),
)
case("a_revised_prompt", "generate answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(revised_prompt="a paper fox"))))
case("no_usage_said", "generate answer usage", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(usage=None)))
case(
    "a_usage_of_its_input_alone",
    "generate answer usage",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(usage={"input_tokens": 12, "cost_in_usd_ticks": 700000000})),
)
case(
    "a_usage_written_as_fractions",
    "generate answer usage",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(usage={"input_tokens": 12.7, "output_tokens": 4160.2})),
)
case("no_image_answered", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer({"data": []}))
case("images_answered_as_null", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer({"data": None}))
case("fewer_images_than_asked", "failure answer", IMAGE_GENERATE, CONFIG, asked(n=2), answer(drawn()))
case("more_images_than_asked", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(), image())))
case(
    "an_image_as_a_url",
    "failure answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    answer(drawn(image(None, url="https://imgen.x.ai/fox.jpg"))),
)
case("an_image_of_no_bytes", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer(drawn(image(""))))
case(
    "the_second_image_without_bytes",
    "failure answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(n=2),
    answer(drawn(image(), image(None))),
)
case("an_answer_that_is_no_object", "failure answer", IMAGE_GENERATE, CONFIG, asked(), answer([1, 2]))
case(
    "an_answer_in_html",
    "failure answer",
    IMAGE_GENERATE,
    CONFIG,
    asked(),
    page("<html><body>Service unavailable</body></html>", 200),
)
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
    CONFIG,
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
case("an_edit_with_a_configured_quality", "edit answer options", IMAGE_GENERATE, QUALITY, edited(), answer(drawn()))
case("an_edit_on_a_model_the_catalogue_does_not_know", "edit answer", IMAGE_GENERATE, UNKNOWN, edited(), answer(drawn()))
case("references_on_a_model_that_does_not_edit", "refused", IMAGE_GENERATE, NO_EDIT, edited())
case(
    "a_reference_that_is_no_base64",
    "refused",
    IMAGE_GENERATE,
    CONFIG,
    edited(reference_images=[part(), part("not*base64")]),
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
case("a_refusal_of_a_long_body", "failure status", IMAGE_GENERATE, CONFIG, asked(), page("x" * 800, 400, "text/plain"))
case("an_edit_refused", "failure status", IMAGE_GENERATE, CONFIG, edited(), refused(422, "The reference is too large."))
case("never_connected", "failure transport", IMAGE_GENERATE, CONFIG, asked(), REFUSED)
case("lost_once_sent", "failure transport", IMAGE_GENERATE, CONFIG, asked(), half(drawn(), LOST))
case("timed_out_once_sent", "failure transport", IMAGE_GENERATE, CONFIG, asked(), half(drawn(), TIMEOUT))

UNSENT_GEOMETRY = (
    "A possible defect: Python passes aspect_ratio and resolution to the SDK's images.generate, "
    "which takes neither, so a generation with a size or a configured resolution fails before "
    "its request; xAI's REST reference lists both in the body of /v1/images/generations, and "
    "an edit, posted as JSON, sends them."
)
annotate(CASES, "questioned", {"a_size": UNSENT_GEOMETRY, "a_configured_resolution": UNSENT_GEOMETRY})
