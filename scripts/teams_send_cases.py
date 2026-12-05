"""The cases ``generate_teams_cases.py`` runs on RoomKit's Python Microsoft
Teams provider's calls that reach Microsoft: what each asks Microsoft Entra
for the bot's token (MSAL: the tenant's OpenID configuration, then its token
endpoint, with a client secret or a certificate's signed assertion), what it
asks a channel's connector (a message sent or answering a thread, a
conversation created, the roster read), what it keeps of a conversation, and
what it gives back, for a refusal of either too.

A send's request is the activity the bot received, whose conversation
reference it saves first, the content of the event the room delivers, the
thread it answers, and the conversation it is sent to; a creation's, its
arguments; a roster read's, the activity and the member or the most members.
"""

from __future__ import annotations

import base64
import datetime
from pathlib import Path
from typing import Any

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.x509.oid import NameOID
from sms_capture import media, picture, rich, text
from wire_capture import KEY, REFUSED, TIMED_OUT, Case, Reply, answer, registrar

CASES: list[Case] = []
case = registrar(CASES)

# The calls a case runs.
SEND = "teams_send"
CREATE_PERSONAL = "teams_create_personal_conversation"
CREATE_CHANNEL = "teams_create_channel_conversation"
GET_MEMBER = "teams_get_member"
LIST_MEMBERS = "teams_list_members"
SAVE_REFERENCE = "teams_save_conversation_reference"

LOGIN = "https://login.microsoftonline.com"
# The tenant botframework.com is, as Entra names it in its token endpoint.
BOTFRAMEWORK_TENANT = "d6d49420-f39b-4df7-a1dc-d59a935871db"
TENANT = "11111111-2222-3333-4444-555555555555"
SERVICE_URL = "https://smba.trafficmanager.net/amer/"
APP_ID = "00000000-0000-0000-0000-0000000000b0"

# The test-only key the certificate's assertion is signed with, and the
# certificate made of it: never a key of any bot.
TEST_KEY = (
    Path(__file__).resolve().parent.parent
    / "crates/roomkit-providers-teams/tests/fixtures/test-only-rsa-pkcs8.der"
)


def _certificate() -> tuple[str, str, str]:
    """The test key's PEM, a certificate of it as PEM, and its SHA-1
    thumbprint in hexadecimal: the same at every run."""
    key = serialization.load_der_private_key(TEST_KEY.read_bytes(), password=None)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "test-only-bot")])
    start = datetime.datetime(2026, 1, 1, tzinfo=datetime.UTC)
    made = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(key.public_key())  # type: ignore[arg-type]
        .serial_number(1)
        .not_valid_before(start)
        .not_valid_after(start + datetime.timedelta(days=3650))
        .sign(key, hashes.SHA256())  # type: ignore[arg-type]
    )
    der = base64.b64encode(TEST_KEY.read_bytes()).decode()
    lines = [der[at : at + 64] for at in range(0, len(der), 64)]
    pem = "-----BEGIN PRIVATE KEY-----\n" + "\n".join(lines) + "\n-----END PRIVATE KEY-----\n"
    public = made.public_bytes(serialization.Encoding.PEM).decode()
    return pem, public, made.fingerprint(hashes.SHA1()).hex().upper()  # nosec B303


PRIVATE_KEY, PUBLIC_CERTIFICATE, THUMBPRINT = _certificate()

PASSWORD = {"app_id": APP_ID, "app_password": KEY}
IN_TENANT = {**PASSWORD, "tenant_id": TENANT}
CERTIFICATE = {
    "app_id": APP_ID,
    "certificate_thumbprint": THUMBPRINT,
    "certificate_private_key": PRIVATE_KEY,
}
WITH_PUBLIC = {**CERTIFICATE, "certificate_public": PUBLIC_CERTIFICATE}

CHANNEL = "19:general@thread.tacv2"
TEAM = "19:team@thread.tacv2"
PERSONAL = "a:1personal-chat-with-alice"


def activity(conversation: dict[str, Any], **more: Any) -> dict[str, Any]:
    """A message the bot received, as the request body holds it."""
    return {
        "type": "message",
        "id": "1700000000001",
        "timestamp": "2026-12-01T10:00:00.000Z",
        "channelId": "msteams",
        "serviceUrl": SERVICE_URL,
        "from": {"id": "29:alice", "name": "Alice", "aadObjectId": "aad-alice"},
        "conversation": conversation,
        "recipient": {"id": "28:" + APP_ID, "name": "Bot"},
        "locale": "fr-FR",
        "text": "hello",
        **more,
    }


IN_CHANNEL = activity(
    {"id": CHANNEL, "conversationType": "channel", "isGroup": True, "tenantId": TENANT},
    channelData={"team": {"id": TEAM}, "channel": {"id": CHANNEL}, "tenant": {"id": TENANT}},
)
IN_PERSONAL = activity(
    {"id": PERSONAL, "conversationType": "personal", "tenantId": TENANT},
    channelData={"tenant": {"id": TENANT}},
)


def message(
    content: dict[str, Any] | None = None,
    to: str = CHANNEL,
    received: dict[str, Any] = IN_CHANNEL,
    thread_id: str | None = None,
) -> dict[str, Any]:
    """What a send is handed: the activity whose reference is saved first,
    then the event's content, its thread and the conversation."""
    content = content if content is not None else text("Your order has shipped.")
    return {"received": received, "content": content, "thread_id": thread_id, "to": to}


# -- What Microsoft answers ------------------------------------------------------------


def configuration(tenant: str = BOTFRAMEWORK_TENANT) -> Reply:
    """Entra's OpenID configuration of a tenant."""
    return answer(
        {
            "token_endpoint": f"{LOGIN}/{tenant}/oauth2/v2.0/token",
            "authorization_endpoint": f"{LOGIN}/{tenant}/oauth2/v2.0/authorize",
            "issuer": f"{LOGIN}/{tenant}/v2.0",
            "jwks_uri": f"{LOGIN}/{tenant}/discovery/v2.0/keys",
        }
    )


def token(value: str = "bot-token-1", expires_in: int = 3599) -> Reply:
    return answer(
        {
            "token_type": "Bearer",
            "expires_in": expires_in,
            "ext_expires_in": expires_in,
            "access_token": value,
        }
    )


def entra_error(status: int, error: str, description: str) -> Reply:
    return answer(
        {
            "error": error,
            "error_description": description,
            "error_codes": [7000215],
            "trace_id": "trace-1",
            "correlation_id": "correlation-1",
        },
        status,
    )


def connector_error(status: int, code: str, words: str) -> Reply:
    return answer({"error": {"code": code, "message": words}}, status)


TOKEN = (configuration(), token())
# Entra's instance discovery, which MSAL asks after a refusal of the token.
INSTANCES = answer(
    {
        "tenant_discovery_endpoint": f"{LOGIN}/common/v2.0/.well-known/openid-configuration",
        "api-version": "1.1",
        "metadata": [
            {
                "preferred_network": "login.microsoftonline.com",
                "preferred_cache": "login.windows.net",
                "aliases": [
                    "login.microsoftonline.com",
                    "login.windows.net",
                    "login.microsoft.com",
                    "sts.windows.net",
                ],
            }
        ],
    }
)
SENT = answer({"id": "1700000000099"})
CREATED = answer({"id": "a:new-conversation", "activityId": "1700000000050"})


def member(number: int, **more: Any) -> dict[str, Any]:
    return {
        "id": f"29:user-{number}",
        "name": f"User {number}",
        "aadObjectId": f"aad-{number}",
        "email": f"user{number}@example.com",
        "userPrincipalName": f"user{number}@example.com",
        "tenantId": TENANT,
        "userRole": "user",
        **more,
    }


def members_page(continuation: str | None, *members: dict[str, Any]) -> Reply:
    page: dict[str, Any] = {"members": list(members)}
    if continuation is not None:
        page["continuationToken"] = continuation
    return answer(page)


SENT_KIND = "send answer"
TOKEN_KIND = "token"
REFUSAL = "refusal"
CREATION = "creation"
ROSTER = "roster"

# -- A message ------------------------------------------------------------------------

case("a_message_to_a_channel", SENT_KIND, SEND, PASSWORD, message(), *TOKEN, SENT)
case(
    "a_reply_in_a_thread",
    SENT_KIND,
    SEND,
    PASSWORD,
    message(thread_id="1700000000001"),
    *TOKEN,
    SENT,
)
case(
    "a_message_to_a_personal_chat",
    SENT_KIND,
    SEND,
    PASSWORD,
    message(to=PERSONAL, received=IN_PERSONAL),
    *TOKEN,
    SENT,
)
case(
    "text_beyond_ascii",
    SENT_KIND,
    SEND,
    PASSWORD,
    message(text('Café ✓ 日本 \U0001f680 "quoted" \\ <b>')),
    *TOKEN,
    SENT,
)
case(
    "a_rich_text",
    SENT_KIND,
    SEND,
    PASSWORD,
    message(rich("**Shipped** today", format="markdown")),
    *TOKEN,
    SENT,
)
case(
    "an_answer_without_an_id",
    SENT_KIND,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    answer({}),
)
case("an_empty_message", SENT_KIND, SEND, PASSWORD, message(text("")))
case(
    "a_conversation_never_seen",
    SENT_KIND,
    SEND,
    PASSWORD,
    message(to="19:another@thread.tacv2"),
)

# -- A change of an activity it sent, by Teams' ids (RMK-2456) -----------------------------

CHANGE = "change"
TARGET = "evt-target"
SENT_ID = "1700000000099"
OTHER_ID = "1700000000100"
DELETED = Reply(status=200, headers={}, text="")
BUSY = connector_error(503, "ServiceUnavailable", "The service is busy.")


def edit(new: dict[str, Any], ids: list[str] | None = None) -> dict[str, Any]:
    """An edit of the activity the ids name, as the room delivers it."""
    return {
        "type": "edit",
        "target_event_id": TARGET,
        "new_content": new,
        "target_provider_message_ids": ids,
    }


def delete(ids: list[str] | None) -> dict[str, Any]:
    """A delete of the activities the ids name, as the room delivers it."""
    return {"type": "delete", "target_event_id": TARGET, "target_provider_message_ids": ids}


FIXED = edit(text("Your order has shipped, fixed."), [SENT_ID])
case("an_edit_by_teams_id", CHANGE, SEND, PASSWORD, message(FIXED), *TOKEN, SENT)
case(
    "an_edit_in_a_personal_chat",
    CHANGE,
    SEND,
    PASSWORD,
    message(FIXED, to=PERSONAL, received=IN_PERSONAL),
    *TOKEN,
    SENT,
)
case(
    "an_edit_refused",
    CHANGE,
    SEND,
    PASSWORD,
    message(FIXED),
    *TOKEN,
    connector_error(404, "ActivityNotFound", "The activity was not found."),
)
case(
    "an_edit_tried_again_after_a_busy_connector",
    CHANGE,
    SEND,
    PASSWORD,
    message(FIXED),
    *TOKEN,
    BUSY,
    SENT,
)
case(
    "an_edit_of_several_activities",
    CHANGE,
    SEND,
    PASSWORD,
    message(edit(text("Fixed."), [SENT_ID, OTHER_ID])),
)
case("an_edit_to_a_picture", CHANGE, SEND, PASSWORD, message(edit(media(picture(1)), [SENT_ID])))
case("an_edit_naming_no_activity", CHANGE, SEND, PASSWORD, message(edit(text("Fixed."))))
case(
    "a_delete_of_one_activity", CHANGE, SEND, PASSWORD, message(delete([SENT_ID])), *TOKEN, DELETED
)
case(
    "a_delete_of_two_activities",
    CHANGE,
    SEND,
    PASSWORD,
    message(delete([SENT_ID, OTHER_ID])),
    *TOKEN,
    DELETED,
    DELETED,
)
case(
    "a_delete_refused_at_its_first_activity",
    CHANGE,
    SEND,
    PASSWORD,
    message(delete([SENT_ID, OTHER_ID])),
    *TOKEN,
    connector_error(404, "ActivityNotFound", "The activity was not found."),
)
case(
    "a_delete_refused_once_one_is_gone",
    CHANGE,
    SEND,
    PASSWORD,
    message(delete([SENT_ID, OTHER_ID])),
    *TOKEN,
    DELETED,
    connector_error(403, "Forbidden", "The bot cannot delete this activity."),
)
case(
    "a_delete_tried_again_after_a_busy_connector",
    CHANGE,
    SEND,
    PASSWORD,
    message(delete([SENT_ID])),
    *TOKEN,
    BUSY,
    DELETED,
)
case("a_delete_naming_no_activity", CHANGE, SEND, PASSWORD, message(delete([])))
case(
    "a_change_of_a_conversation_never_seen",
    CHANGE,
    SEND,
    PASSWORD,
    message(delete([SENT_ID]), to="19:another@thread.tacv2"),
)
case(
    "an_unsupported_change_of_a_conversation_never_seen",
    CHANGE,
    SEND,
    PASSWORD,
    message(edit(text("Fixed."), [SENT_ID, OTHER_ID]), to="19:another@thread.tacv2"),
)

# A delete tried again after a try that timed out (HITL 27ccc950): by
# urllib3, which tries a DELETE again after a read that timed out, or by a
# delivery's retry, the same event sent twice. Teams' answer to an activity
# it no longer holds (Microsoft Teams, status codes from bot conversational
# APIs): 404 ActivityNotFoundInConversation.
GONE = connector_error(404, "ActivityNotFoundInConversation", "Conversation not found.")
ONE = message(delete([SENT_ID]))
TWO = message(delete([SENT_ID, OTHER_ID]))
case(
    "a_delete_tried_again_after_a_timeout_already_made",
    CHANGE,
    SEND,
    PASSWORD,
    ONE,
    *TOKEN,
    TIMED_OUT,
    GONE,
)
case(
    "a_second_delete_tried_again_after_a_timeout_already_made",
    CHANGE,
    SEND,
    PASSWORD,
    TWO,
    *TOKEN,
    DELETED,
    TIMED_OUT,
    GONE,
)
case(
    "a_delete_retried_after_every_try_timed_out_already_made",
    CHANGE,
    SEND,
    PASSWORD,
    {"twice": True, **ONE},
    *TOKEN,
    TIMED_OUT,
    TIMED_OUT,
    TIMED_OUT,
    TIMED_OUT,
    GONE,
)
case(
    "a_retry_reads_its_first_activity_alone_as_already_deleted",
    CHANGE,
    SEND,
    PASSWORD,
    {"twice": True, **TWO},
    *TOKEN,
    TIMED_OUT,
    TIMED_OUT,
    TIMED_OUT,
    TIMED_OUT,
    GONE,
    GONE,
)
case("an_activity_gone_without_a_timeout", CHANGE, SEND, PASSWORD, ONE, *TOKEN, GONE)
case(
    "an_activity_gone_after_a_refusal",
    CHANGE,
    SEND,
    PASSWORD,
    {"twice": True, **ONE},
    *TOKEN,
    connector_error(403, "NotEnoughPermissions", "Forbidden."),
    GONE,
)

# -- The bot's token --------------------------------------------------------------------

case(
    "a_token_of_the_bot_s_tenant",
    TOKEN_KIND,
    SEND,
    IN_TENANT,
    message(),
    configuration(TENANT),
    token(),
    SENT,
)
case(
    "a_token_by_certificate",
    TOKEN_KIND,
    SEND,
    CERTIFICATE,
    message(),
    *TOKEN,
    SENT,
)
case(
    "a_token_by_certificate_with_its_public_certificate",
    TOKEN_KIND,
    SEND,
    WITH_PUBLIC,
    message(),
    *TOKEN,
    SENT,
)
case(
    "a_second_message_keeps_the_token",
    TOKEN_KIND,
    SEND,
    PASSWORD,
    {"twice": True, **message()},
    *TOKEN,
    SENT,
    SENT,
)
case(
    "entra_refuses_the_secret",
    TOKEN_KIND,
    SEND,
    PASSWORD,
    message(),
    configuration(),
    entra_error(401, "invalid_client", "AADSTS7000215: Invalid client secret provided."),
    INSTANCES,
)
case(
    "entra_s_configuration_unreachable",
    TOKEN_KIND,
    SEND,
    PASSWORD,
    message(),
    REFUSED,
    REFUSED,
)
case(
    "entra_s_configuration_refused",
    TOKEN_KIND,
    SEND,
    PASSWORD,
    message(),
    entra_error(404, "invalid_tenant", "AADSTS90002: Tenant not found."),
)
case(
    "entra_s_token_endpoint_times_out",
    TOKEN_KIND,
    SEND,
    PASSWORD,
    message(),
    configuration(),
    TIMED_OUT,
)


def entra_case(name: str, *replies: Reply) -> None:
    case(name, TOKEN_KIND, SEND, PASSWORD, message(), *replies)


entra_case(
    "entra_refuses_without_a_description",
    configuration(),
    answer({"error": "invalid_scope"}, 400),
    INSTANCES,
)
entra_case("entra_answers_no_token", configuration(), answer({"token_type": "Bearer"}))
entra_case(
    "entra_s_token_endpoint_fails",
    configuration(),
    Reply(status=500, headers={"content-type": "text/html"}, text="<html>busy</html>"),
)
entra_case("entra_s_token_endpoint_unreachable", configuration(), REFUSED, REFUSED)
entra_case(
    "entra_s_configuration_fails",
    Reply(status=503, headers={"content-type": "text/plain"}, text="busy"),
)
entra_case(
    "entra_s_configuration_is_no_json",
    Reply(status=200, headers={"content-type": "text/html"}, text="<html>sign in</html>"),
)
entra_case(
    "entra_s_configuration_names_no_token_endpoint",
    answer({"authorization_endpoint": f"{LOGIN}/x/oauth2/v2.0/authorize"}),
)
entra_case(
    "a_token_without_its_lifetime",
    configuration(),
    answer({"token_type": "Bearer", "access_token": "bot-token-1"}),
    SENT,
)

# -- The connector's refusals --------------------------------------------------------------

case(
    "the_bot_is_not_in_the_conversation",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    connector_error(403, "BotNotInConversationRoster", "The bot is not part of the roster."),
)
case(
    "the_conversation_is_gone",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    connector_error(404, "ConversationNotFound", "Conversation not found."),
)
case(
    "the_connector_is_throttled",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    Reply(status=429, headers={"content-type": "application/json", "retry-after": "2"}, body={}),
)
case(
    "the_connector_fails",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    connector_error(503, "ServiceUnavailable", "Try again later."),
)
case(
    "the_connector_is_unreachable",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    REFUSED,
    REFUSED,
    REFUSED,
    REFUSED,
)
case(
    "the_connector_is_reached_on_a_second_try",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    REFUSED,
    SENT,
)
case(
    "the_connector_times_out",
    REFUSAL,
    SEND,
    PASSWORD,
    message(),
    *TOKEN,
    TIMED_OUT,
)

# -- A conversation the bot starts ----------------------------------------------------------


def personal(user_id: str = "29:carol", tenant_id: str | None = None) -> dict[str, Any]:
    return {"service_url": SERVICE_URL, "user_id": user_id, "tenant_id": tenant_id}


def in_channel(channel_id: str = CHANNEL, tenant_id: str | None = None) -> dict[str, Any]:
    return {"service_url": SERVICE_URL, "channel_id": channel_id, "tenant_id": tenant_id}


case("a_personal_conversation", CREATION, CREATE_PERSONAL, PASSWORD, personal(), *TOKEN, CREATED)
case(
    "a_personal_conversation_in_a_tenant",
    CREATION,
    CREATE_PERSONAL,
    IN_TENANT,
    personal(tenant_id="22222222-0000-0000-0000-000000000000"),
    configuration(TENANT),
    token(),
    CREATED,
)
case("a_channel_conversation", CREATION, CREATE_CHANNEL, PASSWORD, in_channel(), *TOKEN, CREATED)
case(
    "a_conversation_without_an_id",
    CREATION,
    CREATE_PERSONAL,
    PASSWORD,
    personal(),
    *TOKEN,
    answer({"activityId": "1700000000050"}),
)
case(
    "a_conversation_refused",
    CREATION,
    CREATE_CHANNEL,
    PASSWORD,
    in_channel(),
    *TOKEN,
    connector_error(403, "Forbidden", "The bot is not installed in this team."),
)

# -- The roster --------------------------------------------------------------------------------


def roster(received: dict[str, Any] = IN_CHANNEL, **more: Any) -> dict[str, Any]:
    return {"received": received, **more}


case(
    "a_member_of_a_team",
    ROSTER,
    GET_MEMBER,
    PASSWORD,
    roster(member_id="29:user-1"),
    *TOKEN,
    answer(member(1)),
)
case(
    "a_member_of_a_personal_chat",
    ROSTER,
    GET_MEMBER,
    PASSWORD,
    roster(IN_PERSONAL, member_id="29:alice"),
    *TOKEN,
    answer(member(1, id="29:alice", name="Alice", userRole="guest")),
)
case(
    "a_member_the_roster_lacks",
    ROSTER,
    GET_MEMBER,
    PASSWORD,
    roster(member_id="29:nobody"),
    *TOKEN,
    connector_error(404, "MemberNotFoundInConversation", "Member not found."),
)
case(
    "every_member_page_by_page",
    ROSTER,
    LIST_MEMBERS,
    PASSWORD,
    roster(max_count=None),
    *TOKEN,
    members_page("page-2", member(1), member(2)),
    members_page(None, member(3, email=None, userPrincipalName=None, userRole=None)),
)
case(
    "the_most_members",
    ROSTER,
    LIST_MEMBERS,
    PASSWORD,
    roster(max_count=3),
    *TOKEN,
    members_page("page-2", member(1), member(2)),
    members_page("page-3", member(3), member(4)),
)
case(
    "the_members_of_a_personal_chat",
    ROSTER,
    LIST_MEMBERS,
    PASSWORD,
    roster(IN_PERSONAL, max_count=None),
    *TOKEN,
    members_page(None, member(1, id="29:alice")),
)
case(
    "a_page_that_fails",
    ROSTER,
    LIST_MEMBERS,
    PASSWORD,
    roster(max_count=None),
    *TOKEN,
    members_page("page-2", member(1)),
    connector_error(500, "InternalServerError", "Something went wrong."),
    connector_error(500, "InternalServerError", "Something went wrong."),
    connector_error(500, "InternalServerError", "Something went wrong."),
    connector_error(500, "InternalServerError", "Something went wrong."),
)

# -- A conversation's reference kept --------------------------------------------------------


def kept(received: Any) -> dict[str, Any]:
    return {"received": received}


def changed(base: dict[str, Any], **members: Any) -> dict[str, Any]:
    """``base`` with ``members`` set, a member set to ``DROPPED`` removed."""
    written = {**base, **members}
    return {name: value for name, value in written.items() if value is not DROPPED}


DROPPED = object()
SAVED = "reference"
CONVERSATION = IN_CHANNEL["conversation"]

case("a_channel_message_kept", SAVED, SAVE_REFERENCE, PASSWORD, kept(IN_CHANNEL))
case("a_personal_message_kept", SAVED, SAVE_REFERENCE, PASSWORD, kept(IN_PERSONAL))
case(
    "a_conversation_update_keeps_no_activity_id",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, type="conversationUpdate")),
)
for channel in ("webchat", "directline", "emulator"):
    case(
        f"a_{channel}_message_kept",
        SAVED,
        SAVE_REFERENCE,
        PASSWORD,
        kept(changed(IN_CHANNEL, channelId=channel)),
    )
case(
    "members_botbuilder_does_not_know",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(
        changed(
            IN_CHANNEL,
            **{
                "from": {**IN_CHANNEL["from"], "role": "user", "userRole": "guest", "x": 1},
                "conversation": {**CONVERSATION, "tenantID": TENANT, "extra": [1]},
                "recipient": {"id": "28:bot", "properties": {"a": [1, {"b": None}]}},
                "replyToId": "1700000000000",
            },
        )
    ),
)
case(
    "members_that_are_null",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(
        changed(
            IN_CHANNEL,
            locale=None,
            **{
                "from": {"id": "29:alice", "name": None},
                "conversation": {**CONVERSATION, "name": None},
            },
        )
    ),
)
case(
    "members_that_are_absent",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(
        changed(
            IN_CHANNEL,
            id=DROPPED,
            locale=DROPPED,
            serviceUrl=DROPPED,
            recipient=DROPPED,
            **{"from": DROPPED},
        )
    ),
)
case(
    "values_that_are_no_text",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(
        changed(
            IN_CHANNEL,
            id=1700000000001,
            locale=True,
            **{
                "from": {"id": 29, "name": 1.5, "aadObjectId": False},
                "conversation": {
                    **CONVERSATION,
                    "conversationType": ["channel"],
                    "tenantID": {"a": 1},
                },
            },
        )
    ),
)
for flag in ("true", "False", "1", 0, "yes", None):
    case(
        f"is_group_written_{flag}".lower(),
        SAVED,
        SAVE_REFERENCE,
        PASSWORD,
        kept(changed(IN_CHANNEL, conversation={**CONVERSATION, "isGroup": flag})),
    )
case(
    "a_received_conversation_without_an_id",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, conversation={"conversationType": "channel"})),
)
case(
    "a_conversation_with_an_empty_id",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, conversation={"id": ""})),
)
case(
    "no_conversation",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, conversation=DROPPED)),
)
case(
    "a_conversation_id_that_is_a_number",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, conversation={"id": 42})),
)
case(
    "a_sender_that_is_no_object",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, **{"from": "29:alice"})),
)
case(
    "a_conversation_that_is_no_object",
    SAVED,
    SAVE_REFERENCE,
    PASSWORD,
    kept(changed(IN_CHANNEL, conversation="19:general@thread.tacv2")),
)
