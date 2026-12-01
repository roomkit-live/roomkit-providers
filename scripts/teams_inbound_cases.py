"""The inbound cases ``generate_teams_cases.py`` runs on RoomKit's Python
Teams readers: what ``parse_teams_webhook``, ``parse_teams_activity``,
``is_bot_added`` and ``parse_teams_reactions`` make of the JSON of a Bot
Framework activity, and what they skip or refuse.
"""

from __future__ import annotations

from typing import Any

from sms_capture import INBOUND
from wire_capture import Case, registrar

CASES: list[Case] = []
case = registrar(CASES)

CHANNEL = "teams-main"
BOT = "28:bot-aad-1"
USER = "29:user-aad-1"
SERVICE_URL = "https://smba.trafficmanager.net/emea/"


def activity(**fields: Any) -> dict[str, Any]:
    """A message in a personal chat, ``fields`` replaced, a field given
    ``None`` left out."""
    written: dict[str, Any] = {
        "type": "message",
        "id": "1767225600000",
        "timestamp": "2026-01-01T00:00:00.000Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": {"id": USER, "name": "Alice", "aadObjectId": "aad-alice"},
        "conversation": {"id": "a:1personal", "conversationType": "personal", "tenantId": "t-1"},
        "recipient": {"id": BOT, "name": "RoomBot"},
        "text": "Hello from Teams",
        "channelData": {"tenant": {"id": "t-1"}},
    }
    written.update(fields)
    return {name: value for name, value in written.items() if value is not None}


def group(text: str = "<at>RoomBot</at> Hello group", **fields: Any) -> dict[str, Any]:
    """A message in a group chat that mentions the bot."""
    return activity(
        **{
            "conversation": {"id": "19:group@thread.v2", "conversationType": "groupChat", "isGroup": True},
            "text": text,
            "entities": [
                {"type": "mention", "mentioned": {"id": BOT, "name": "RoomBot"}, "text": "<at>RoomBot</at>"}
            ],
            **fields,
        }
    )


def update(**fields: Any) -> dict[str, Any]:
    """A conversationUpdate: the bot added to a team's channel."""
    return activity(
        **{
            "type": "conversationUpdate",
            "text": None,
            "conversation": {"id": "19:general@thread.tacv2", "conversationType": "channel", "isGroup": True},
            "membersAdded": [{"id": BOT}],
            "channelData": {"team": {"id": "19:team@thread.tacv2"}, "tenant": {"id": "t-1"}},
            **fields,
        }
    )


def reaction(**fields: Any) -> dict[str, Any]:
    """A messageReaction: Alice liked a message."""
    return activity(
        **{
            "type": "messageReaction",
            "text": None,
            "replyToId": "1767225500000",
            "reactionsAdded": [{"type": "like"}],
            **fields,
        }
    )


def webhook(name: str, kinds: str, payload: Any) -> None:
    case(f"webhook_{name}", kinds, INBOUND, {}, {"reader": "parse_teams_webhook", "payload": payload, "channel_id": CHANNEL})


def activity_of(name: str, kinds: str, payload: Any) -> None:
    case(f"activity_{name}", kinds, INBOUND, {}, {"reader": "parse_teams_activity", "payload": payload})


def added(name: str, kinds: str, payload: Any, bot_id: str | None = None) -> None:
    request: dict[str, Any] = {"reader": "is_bot_added", "payload": payload}
    if bot_id is not None:
        request["bot_id"] = bot_id
    case(f"added_{name}", kinds, INBOUND, {}, request)


def reactions(name: str, kinds: str, payload: Any) -> None:
    case(f"reactions_{name}", kinds, INBOUND, {}, {"reader": "parse_teams_reactions", "payload": payload})


TEXT = "inbound text"
SKIPPED = "inbound skipped"
MALFORMED = "inbound malformed"
LIFECYCLE = "inbound lifecycle"
REACTION = "inbound reaction"

# -- parse_teams_webhook --------------------------------------------------------------

webhook("a_personal_message", TEXT, activity())
webhook("a_group_message_mentioning_the_bot", TEXT, group())
webhook("a_group_message_without_the_mention", TEXT, group(entities=[]))
webhook("a_channel_message", TEXT, group(conversation={"id": "19:general@thread.tacv2", "conversationType": "channel"}))
webhook("a_group_by_is_group_alone", TEXT, group(conversation={"id": "19:g@thread.v2", "isGroup": True}))
webhook("is_group_a_truthy_text", TEXT, group(conversation={"id": "19:g@thread.v2", "isGroup": "yes"}))
webhook("is_group_false_and_a_group_type", TEXT, group(conversation={"id": "19:g", "isGroup": False, "conversationType": "groupChat"}))
webhook("is_group_zero", TEXT, activity(conversation={"id": "a:1", "isGroup": 0}))
webhook("two_mentions_stripped", TEXT, group("<at>RoomBot</at> hi <at>Bob</at>  there"))
webhook("a_mention_with_a_tag_inside", TEXT, group("<at>Room<b>Bot</b></at> hi"))
webhook("a_personal_message_keeps_its_tags", TEXT, activity(text="<at>RoomBot</at> hello"))
webhook("text_with_surrounding_space", TEXT, activity(text="  padded \n"))
webhook("text_beyond_ascii", TEXT, activity(text="Bonjour ✓ 📦 ünïcödé"))
webhook("text_between_file_separators", TEXT, activity(text="\x1cHello\x1f"))
webhook("a_reply_in_a_thread", TEXT, group(replyToId="1767225500000"))
webhook("an_empty_reply_to_id", TEXT, activity(replyToId=""))
webhook("no_activity_id", TEXT, activity(id=None))
webhook("an_empty_activity_id", TEXT, activity(id=""))
webhook("a_blank_activity_id", TEXT, activity(id="  "))
webhook("no_sender", TEXT, activity(**{"from": None}))
webhook("no_conversation", TEXT, activity(conversation=None))
webhook("no_recipient_in_a_group", TEXT, group(recipient=None))
webhook("a_mention_of_someone_else", TEXT, group(entities=[{"type": "mention", "mentioned": {"id": "29:bob"}}]))
webhook("a_mention_without_mentioned", TEXT, group(entities=[{"type": "mention"}]))
webhook("entities_of_other_types", TEXT, group(entities=[{"type": "clientInfo", "locale": "fr-FR"}]))
webhook("no_service_url_nor_tenant", TEXT, activity(serviceUrl=None, channelData=None))
webhook("attachments_kept_in_the_raw_payload", TEXT, activity(attachments=[{"contentType": "image/png", "contentUrl": "https://example.com/a.png"}]))
webhook("an_empty_text", SKIPPED, activity(text=""))
webhook("a_text_of_spaces", SKIPPED, activity(text="   "))
webhook("no_text", SKIPPED, activity(text=None))
webhook("a_mention_alone_in_a_group", SKIPPED, group("<at>RoomBot</at>"))
webhook("a_conversation_update", SKIPPED, update())
webhook("no_type", SKIPPED, activity(type=None))
webhook("an_empty_payload", SKIPPED, {})
webhook("text_null", MALFORMED, activity(text=None) | {"text": None})
webhook("text_a_number", MALFORMED, activity(text=42))
webhook("conversation_a_text", MALFORMED, activity(conversation="a:1"))
webhook("sender_a_list", MALFORMED, activity(**{"from": ["29:x"]}))
webhook("entities_a_text_in_a_group", MALFORMED, group(entities="mention"))
webhook("an_entity_a_text", MALFORMED, group(entities=["mention"]))
webhook("channel_data_a_list", MALFORMED, activity(channelData=["t-1"]))
webhook("tenant_a_text", MALFORMED, activity(channelData={"tenant": "t-1"}))
webhook("recipient_a_text_in_a_group", MALFORMED, group(recipient=BOT))
webhook("an_activity_id_a_number", MALFORMED, activity(id=1767225600000))
webhook("sender_id_a_number", MALFORMED, activity(**{"from": {"id": 29}}))
webhook("a_reply_to_id_a_number", MALFORMED, group(replyToId=1767225500000))
webhook("a_bad_mention_in_a_personal_chat", MALFORMED, activity(entities=[{"type": "mention", "mentioned": "28:bot"}]))
webhook("payload_a_list", MALFORMED, [activity()])

# -- parse_teams_activity -------------------------------------------------------------

activity_of("a_personal_message", LIFECYCLE, activity())
activity_of("a_group_message", LIFECYCLE, group(replyToId="1767225500000"))
activity_of("the_bot_added", LIFECYCLE, update())
activity_of("members_removed", LIFECYCLE, update(membersAdded=None, membersRemoved=[{"id": USER}, {"name": "no id"}]))
activity_of("a_named_conversation", LIFECYCLE, group(conversation={"id": "19:g", "conversationType": "groupChat", "name": "Project"}))
activity_of("is_group_a_truthy_text", LIFECYCLE, activity(conversation={"id": "a:1", "isGroup": "yes"}))
activity_of("an_empty_payload", LIFECYCLE, {})
activity_of("members_added_a_text", MALFORMED, update(membersAdded="28:bot"))
activity_of("a_member_a_text", MALFORMED, update(membersAdded=["28:bot"]))
activity_of("conversation_a_list", MALFORMED, activity(conversation=["a:1"]))
activity_of("payload_a_text", MALFORMED, "conversationUpdate")

# -- is_bot_added ---------------------------------------------------------------------

added("the_bot_added", LIFECYCLE, update())
added("the_bot_among_others", LIFECYCLE, update(membersAdded=[{"id": USER}, {"id": BOT}]))
added("someone_else_added", LIFECYCLE, update(membersAdded=[{"id": USER}]))
added("a_message", LIFECYCLE, activity())
added("a_bot_id_given", LIFECYCLE, update(recipient=None, membersAdded=[{"id": "28:other"}]), bot_id="28:other")
added("a_bot_id_given_that_is_not_added", LIFECYCLE, update(), bot_id="28:other")
added("an_empty_bot_id_given", LIFECYCLE, update(), bot_id="")
added("no_recipient", LIFECYCLE, update(recipient=None))
added("no_members_added", LIFECYCLE, update(membersAdded=None))
added("members_added_empty", LIFECYCLE, update(membersAdded=[]))
added("a_member_a_text", MALFORMED, update(membersAdded=["28:bot-aad-1"]))
added("members_added_a_number", MALFORMED, update(membersAdded=3))
added("recipient_a_text", MALFORMED, update(recipient=BOT))

# -- parse_teams_reactions ------------------------------------------------------------

reactions("a_reaction_added", REACTION, reaction())
reactions("a_reaction_removed", REACTION, reaction(reactionsAdded=None, reactionsRemoved=[{"type": "heart"}]))
reactions("added_and_removed", REACTION, reaction(reactionsAdded=[{"type": "like"}, {"type": "laugh"}], reactionsRemoved=[{"type": "heart"}]))
reactions("a_reaction_without_type", REACTION, reaction(reactionsAdded=[{}]))
reactions("no_reply_to_id", REACTION, reaction(replyToId=None))
reactions("no_sender", REACTION, reaction(**{"from": None}))
reactions("empty_lists", REACTION, reaction(reactionsAdded=[], reactionsRemoved=[]))
reactions("a_message", REACTION, activity())
reactions("a_reaction_a_text", MALFORMED, reaction(reactionsAdded=["like"]))
reactions("reactions_added_a_number", MALFORMED, reaction(reactionsAdded=1))
reactions("sender_a_text", MALFORMED, reaction(**{"from": USER}))
