"""The cases ``generate_buzz_cases.py`` runs on RoomKit's Python Buzz
provider, ``BuzzProvider``, each a call of the provider over a
``BuzzRelaySource`` (started on the fake relay of ``buzz_fake.py`` unless the
case says otherwise):

- ``send``: what it posts to the HTTP bridge of a room's message, by its
  content (a text, a rich message's body, what it has no text of), its
  thread (``channel_data.thread_id``) and its channel (``to``); what it
  refuses before any request (an empty message, a channel that is no UUID,
  a thread that is no event id); what it gives of the bridge's answers (an
  event accepted or not, a refusal and its body, a body that is not JSON)
  and of a request that got none (a connection refused, reset or lost, a
  read that timed out); where the bridge is, by the relay URL's form; a
  proxy variable httpx refuses, which buzzkit's client reads at each post,
  and the words RoomKit's provider gives of it, nothing of the proxy's URL
  repeated but what httpx's refusal of its scheme keeps;
- ``send_reaction`` and ``remove_reaction``: the reaction (kind 7) and the
  deletion (kind 5) posted, and what they refuse before any request;
- a source with no client: ``buzz_not_ready`` for each call.

A request names its method (``method``) and holds its arguments. A case's
configuration holds the keyword arguments of ``BuzzConfig``, its relay URL
naming the fake's port ``<port>``, under ``source``, the source the
provider is built on: ``started`` (connected to the fake), ``never
started``, or ``no client``, and, under ``environment``, the proxy
variables the call is made in, where a case names them.
"""

from __future__ import annotations

from typing import Any

from buzz_events import AGENT_SECRET, CHANNEL, EARLIER, OWN_REACTION, ROOT
from buzz_fake import POSTED
from sms_capture import media, rich, text
from wire_capture import (
    LOST,
    REFUSED,
    RESET,
    TIMED_OUT,
    Case,
    Reply,
    annotate,
    answer,
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

CALL = "buzz_call"
RELAY = "ws://127.0.0.1:<port>"

CONFIG: dict[str, Any] = {"relay_url": RELAY, "private_key": AGENT_SECRET, "source": "started"}


def config(**changes: Any) -> dict[str, Any]:
    return {**CONFIG, **changes}


def send(
    content: dict[str, Any] | None = None, to: str = CHANNEL, thread_id: str | None = None
) -> dict[str, Any]:
    """A send of a room's message: its content, the relay channel, and the
    event's ``channel_data.thread_id``."""
    content = content if content is not None else text("Your order has shipped.")
    return {"method": "send", "content": content, "to": to, "thread_id": thread_id}


def reaction(emoji: str = "👍", target: str = EARLIER) -> dict[str, Any]:
    return {"method": "send_reaction", "target_event_id": target, "emoji": emoji}


def removal(reaction_event_id: str = OWN_REACTION) -> dict[str, Any]:
    return {"method": "remove_reaction", "reaction_event_id": reaction_event_id}


def outcome(accepted: bool = True, message: str = "") -> Reply:
    """The bridge's answer to an event it ingested: its id, whether it was
    accepted, and the relay's message (the relay's ``submit_event``)."""
    return answer({"event_id": POSTED, "accepted": accepted, "message": message})


def refusal(status: int, words: str) -> Reply:
    """The bridge's JSON error (the relay's ``api_error``)."""
    return answer({"error": words}, status)


ACCEPTED = outcome()

# -- A room's message, by its content --------------------------------------------------------

SENT = "send"
case("a_text", SENT, CALL, CONFIG, send(), ACCEPTED)
case(
    "a_text_beyond_ascii",
    SENT,
    CALL,
    CONFIG,
    send(text("Votre commande est partie ✓ 📦 **à bientôt**\nMerci !")),
    ACCEPTED,
)
case("a_rich_message", SENT, CALL, CONFIG, send(rich("**Pick one**")), ACCEPTED)
case(
    "a_rich_message_and_its_plain_text",
    SENT,
    CALL,
    CONFIG,
    send(rich("<b>Pick one</b>", format="html", plain_text="Pick one")),
    ACCEPTED,
)
case(
    "a_system_message",
    SENT,
    CALL,
    CONFIG,
    send({"type": "system", "body": "The room was closed.", "code": "closed"}),
    ACCEPTED,
)
case(
    "a_template_and_its_body",
    SENT,
    CALL,
    CONFIG,
    send({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    ACCEPTED,
)

NOTHING = "send nothing"
case("an_empty_text", NOTHING, CALL, CONFIG, send(text("")))
case(
    "a_picture_by_its_url",
    NOTHING,
    CALL,
    CONFIG,
    send(media("https://cdn.example.com/p/0.jpg", caption="Look")),
)
case(
    "a_template_without_a_body",
    NOTHING,
    CALL,
    CONFIG,
    send({"type": "template", "template_id": "code"}),
)
case(
    "a_location",
    NOTHING,
    CALL,
    CONFIG,
    send({"type": "location", "latitude": 45.5, "longitude": -73.6}),
)

# -- Its thread and its channel ---------------------------------------------------------------

THREAD = "send thread"
case("a_reply_in_a_thread", THREAD, CALL, CONFIG, send(thread_id=ROOT), ACCEPTED)
case("a_thread_id_in_capitals", THREAD, CALL, CONFIG, send(thread_id=ROOT.upper()), ACCEPTED)
case(
    "a_thread_id_that_is_no_event_id",
    THREAD,
    CALL,
    CONFIG,
    send(thread_id="thread-1"),
    ACCEPTED,
)
case("an_empty_thread_id", THREAD, CALL, CONFIG, send(thread_id=""), ACCEPTED)

CHANNEL_KIND = "send channel"
case("a_channel_that_is_no_uuid", CHANNEL_KIND, CALL, CONFIG, send(to="general"))
case("a_channel_in_capitals", CHANNEL_KIND, CALL, CONFIG, send(to=CHANNEL.upper()), ACCEPTED)
case(
    "a_channel_without_hyphens",
    CHANNEL_KIND,
    CALL,
    CONFIG,
    send(to=CHANNEL.replace("-", "")),
    ACCEPTED,
)

# -- The bridge's answer ---------------------------------------------------------------------

ANSWERED = "send answer"
case(
    "an_event_not_accepted",
    ANSWERED,
    CALL,
    CONFIG,
    send(),
    outcome(False, "duplicate: already have this event"),
)
case(
    "an_answer_without_an_event_id",
    ANSWERED,
    CALL,
    CONFIG,
    send(),
    answer({"accepted": True, "message": ""}),
)
case(
    "an_answer_without_accepted",
    ANSWERED,
    CALL,
    CONFIG,
    send(),
    answer({"event_id": POSTED, "message": ""}),
)
case(
    "an_answer_of_another_success_status",
    ANSWERED,
    CALL,
    CONFIG,
    send(),
    answer({"event_id": POSTED, "accepted": True, "message": ""}, 202),
)
case(
    "an_answer_that_is_no_object",
    ANSWERED,
    CALL,
    CONFIG,
    send(),
    answer([POSTED]),
)
case(
    "a_body_that_is_not_json",
    ANSWERED,
    CALL,
    CONFIG,
    send(),
    page("ok", 200, "text/plain"),
)

REFUSED_KIND = "send refused"
case(
    "an_event_refused",
    REFUSED_KIND,
    CALL,
    CONFIG,
    send(),
    refusal(400, "invalid: channel not found"),
)
case(
    "a_sender_not_allowed",
    REFUSED_KIND,
    CALL,
    CONFIG,
    send(),
    refusal(403, "restricted: not a relay member"),
)
case(
    "a_host_the_relay_does_not_serve",
    REFUSED_KIND,
    CALL,
    CONFIG,
    send(),
    refusal(404, "relay: no community is configured for this host"),
)
case(
    "a_rate_limit",
    REFUSED_KIND,
    CALL,
    CONFIG,
    send(),
    Reply(
        status=429,
        headers={"content-type": "application/json", "retry-after": "5"},
        body={"error": "rate limited"},
    ),
)
case(
    "a_server_error",
    REFUSED_KIND,
    CALL,
    CONFIG,
    send(),
    refusal(500, "internal server error"),
)
case(
    "a_gateway_s_page",
    REFUSED_KIND,
    CALL,
    CONFIG,
    send(),
    page("<html><body>502 Bad Gateway</body></html>", 502),
)

UNANSWERED = "send unanswered"
case("a_connection_refused", UNANSWERED, CALL, CONFIG, send(), REFUSED)
case("a_connection_reset", UNANSWERED, CALL, CONFIG, send(), Reply(failure=RESET))
case("a_connection_lost", UNANSWERED, CALL, CONFIG, send(), Reply(failure=LOST))
case("a_read_timed_out", UNANSWERED, CALL, CONFIG, send(), TIMED_OUT)

# -- Where the bridge is ---------------------------------------------------------------------

URL = "send url"
case("a_relay_url_and_its_slash", URL, CALL, config(relay_url=f"{RELAY}/"), send(), ACCEPTED)
case("a_relay_url_and_a_path", URL, CALL, config(relay_url=f"{RELAY}/relay"), send(), ACCEPTED)
case(
    "a_relay_url_given_as_http",
    URL,
    CALL,
    config(relay_url="http://127.0.0.1:<port>"),
    send(),
    ACCEPTED,
)

# -- Through a proxy httpx refuses -----------------------------------------------------------

PROXY = "send proxy"


def proxied(**variables: str) -> dict[str, Any]:
    """A source never started, whose provider's call is made with the
    proxy ``variables`` in the environment."""
    return config(source="never started", environment=variables)


# The shapes of RoomKit's own test (test_a_proxy_httpx_refuses_is_not_repeated),
# each a piece of a password httpx would repeat. An unencoded "/" ends the
# authority, the password's head read as the port.
case(
    "a_proxy_whose_password_holds_a_slash",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="http://user:s3cr/et@proxy.example:3128"),
    send(),
)
case(
    "a_proxy_whose_port_holds_a_quote",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://proxy.example:s3'cr"),
    send(),
)
case(
    "a_proxy_whose_ipv4_address_is_none",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://user:pw@1.2.3.999:3128"),
    send(),
)
case(
    "a_proxy_whose_ipv6_address_is_none",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://user:pw@[s3cr::zz]:3128"),
    send(),
)
case(
    "a_proxy_whose_name_idna_refuses",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://user:pw@s3crét‍́.example:3128"),
    send(),
)
case(
    "a_proxy_whose_password_holds_a_tab",
    PROXY,
    CALL,
    proxied(ALL_PROXY="http://user:s3cr\tet@proxy.example:3128"),
    send(),
)
case(
    "a_proxy_of_another_scheme",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="ftp://user:s3cr@proxy.example:3128"),
    send(),
)
# httpx cuts the authority before the "@": the rest of the password is in
# the URL its refusal names, before the host.
for cut, said in (("/", "slash"), ("#", "hash"), ("?", "question_mark")):
    case(
        f"a_proxy_of_another_scheme_and_a_{said}_in_its_password",
        PROXY,
        CALL,
        proxied(HTTPS_PROXY=f"ftp://user:12{cut}cr3t@proxy.example:3128"),
        send(),
    )
case(
    "a_proxy_of_another_scheme_whose_password_opens_on_a_slash",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="ftp://user:/cr3t@proxy.example:3128"),
    send(),
)
case(
    "a_proxy_whose_password_holds_a_colon_slash_slash",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="user:pa://cr3t@proxy.example:3128"),
    send(),
)
case(
    "a_proxy_of_another_scheme_and_a_quote_in_its_user",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="ftp://us'er:12/cr3t@proxy.example:3128"),
    send(),
)
# httpx writes "http://" before a proxy that names no scheme: a position
# counts it.
case(
    "a_proxy_without_a_scheme_whose_port_is_no_number",
    PROXY,
    CALL,
    proxied(http_proxy="proxy.example:port"),
    send(),
)
case(
    "a_proxy_without_a_scheme_and_a_tab",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="proxy.example\t:3128"),
    send(),
)
# The URL httpx's refusal of a scheme names is written as httpx writes it
# again: the scheme's own port left out (looked up as the scheme is
# written), the host in lower case, the path without its dot segments, a
# space encoded.
case(
    "a_proxy_of_another_scheme_on_its_scheme_s_port",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="ftp://proxy.example:21"),
    send(),
)
case(
    "a_proxy_of_another_scheme_written_in_capitals",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="FTP://User:Pw@Proxy.Example:21/a/../b?q=1 2#f"),
    send(),
)
# httpx reads the proxy of http, then https's, then all's: the first it
# refuses is named.
case(
    "three_proxies_httpx_refuses",
    PROXY,
    CALL,
    proxied(
        ALL_PROXY="http://1.2.3.999",
        HTTPS_PROXY="ftp://proxy.example:3128",
        HTTP_PROXY="http://proxy.example:port",
    ),
    send(),
)
# A star in NO_PROXY: httpx reads no proxy, and posts to the bridge.
case(
    "a_proxy_httpx_refuses_and_no_proxy_for_any_host",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://proxy.example:port", NO_PROXY="example.org, *"),
    send(),
    ACCEPTED,
)
case(
    "a_reaction_through_a_proxy_httpx_refuses",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://user:s3cr/et@proxy.example:3128"),
    reaction(),
)
case(
    "a_removal_through_a_proxy_httpx_refuses",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="ftp://user:12/cr3t@proxy.example:3128"),
    removal(),
)

# -- Through a proxy httpx takes, or refuses past ASCII ----------------------------------------

# A name past ASCII that ends on a dot, the root's: httpx writes it in IDNA
# with its dot, and posts to the bridge, which the proxy of https does not
# serve; or names it so where it refuses the scheme.
case(
    "a_proxy_whose_name_past_ascii_ends_on_a_dot",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://user:pw@\u00fc.example.:3128"),
    send(),
    ACCEPTED,
)
case(
    "a_proxy_of_another_scheme_whose_name_past_ascii_ends_on_a_dot",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="ftp://user:pw@\u00fc.example.:3128"),
    send(),
)
# A letter IDNA 2008 does not take, which UTS 46 maps to another.
case(
    "a_proxy_whose_name_holds_a_full_width_letter",
    PROXY,
    CALL,
    proxied(HTTPS_PROXY="http://user:pw@\uff50roxy.example:3128"),
    send(),
)
# A port Python's int does not read: a sign past ASCII that is no digit.
case(
    "a_proxy_whose_port_holds_a_space_past_ascii",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="http://user:pw@proxy.example:8\u00a00"),
    send(),
)
case(
    "a_proxy_whose_port_holds_a_full_width_digit_and_a_letter",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="http://user:pw@proxy.example:\uff18x"),
    send(),
)
# A port Python's int reads, written otherwise than its number: httpx posts
# through the proxy at the number, 0, where nothing listens.
case(
    "a_proxy_whose_port_is_signed",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="http://user:pw@127.0.0.1:+0"),
    send(),
)
case(
    "a_proxy_whose_port_is_minus_zero",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="http://user:pw@127.0.0.1:-0"),
    send(),
)
case(
    "a_proxy_whose_port_holds_an_underscore",
    PROXY,
    CALL,
    proxied(ALL_PROXY="http://user:pw@127.0.0.1:0_0"),
    send(),
)
case(
    "a_proxy_without_a_scheme_whose_port_opens_on_a_space",
    PROXY,
    CALL,
    proxied(http_proxy="user:pw@127.0.0.1: 0"),
    send(),
)
# An IPv6 range in NO_PROXY: httpx writes it all://[fd00::/8], whose port
# it does not read, and fails the client.
case(
    "a_proxy_and_an_ipv6_range_in_no_proxy",
    PROXY,
    CALL,
    proxied(HTTP_PROXY="http://user:pw@127.0.0.1:0", no_proxy="localhost,10.0.0.0/8,fd00::/8"),
    send(),
)

# -- The source --------------------------------------------------------------------------------

SOURCE = "send source"
case("a_source_never_started", SOURCE, CALL, config(source="never started"), send(), ACCEPTED)
NOT_READY = config(source="no client")
case("a_send_with_no_client", SOURCE, CALL, NOT_READY, send())
case("a_reaction_with_no_client", SOURCE, CALL, NOT_READY, reaction())
case("a_removal_with_no_client", SOURCE, CALL, NOT_READY, removal())

# -- Reactions ---------------------------------------------------------------------------------

REACTED = "reaction"
case("a_reaction", REACTED, CALL, CONFIG, reaction(), ACCEPTED)
case("a_reaction_of_several_characters", REACTED, CALL, CONFIG, reaction("❤️‍🔥"), ACCEPTED)
case("an_empty_reaction", REACTED, CALL, CONFIG, reaction(""), ACCEPTED)
case("a_reaction_of_64_characters", REACTED, CALL, CONFIG, reaction("+" * 64), ACCEPTED)
case("a_reaction_past_64_characters", REACTED, CALL, CONFIG, reaction("+" * 65))
case("a_reaction_to_no_event_id", REACTED, CALL, CONFIG, reaction(target="message-1"))
case(
    "a_reaction_not_accepted",
    REACTED,
    CALL,
    CONFIG,
    reaction(),
    outcome(False, "blocked: reactions are closed"),
)
case(
    "a_reaction_refused",
    REACTED,
    CALL,
    CONFIG,
    reaction(),
    refusal(400, "invalid: reaction target event not found"),
)
case("a_reaction_and_its_connection_refused", REACTED, CALL, CONFIG, reaction(), REFUSED)

REMOVED = "reaction removal"
case("a_reaction_removed", REMOVED, CALL, CONFIG, removal(), ACCEPTED)
case("a_removal_of_no_event_id", REMOVED, CALL, CONFIG, removal("reaction-1"))
case(
    "a_removal_refused",
    REMOVED,
    CALL,
    CONFIG,
    removal(),
    refusal(400, "invalid: deletion target event not found"),
)
case(
    "a_removal_not_accepted",
    REMOVED,
    CALL,
    CONFIG,
    removal(),
    outcome(False, "blocked: not the author of the reaction"),
)

annotate(
    CASES,
    "questioned",
    {
        "a_picture_by_its_url": (
            "A difference to decide: a media message has no body, so the provider refuses it "
            "as empty_message; neither its URL nor its caption is sent."
        ),
    },
)
NO_CLIENT = (
    "The source makes its client when it is built: buzz_not_ready is reached only with the "
    "client taken away (source._client = None)."
)
annotate(
    CASES,
    "note",
    {
        "a_send_with_no_client": NO_CLIENT,
        "a_reaction_with_no_client": NO_CLIENT,
        "a_removal_with_no_client": NO_CLIENT,
    },
)
