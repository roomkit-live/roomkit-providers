"""What the package's ``BotFrameworkTeams`` does of its own, beside what the
replay of the recorded cases holds it to: the store a host gives it is the
one it keeps conversations in, a closed provider refuses what RoomKit's
refuses in its words, and RoomKit's ``TeamsConfig`` builds it."""

from __future__ import annotations

import json
import unittest
from typing import Any

from email_replay import _event
from fake_endpoint import Fake, Whole
from roomkit.providers.teams import TeamsConfig as RoomKitTeamsConfig
from roomkit_providers import _native
from roomkit_providers.teams import (
    ConversationReferenceStore,
    InMemoryConversationReferenceStore,
    TeamsMember,
)
from roomkit_providers.teams.botframework import BotFrameworkTeams, TeamsConfig, parse_teams_webhook
from sms_replay import secrets_of

SERVICE_URL = "https://smba.trafficmanager.net/amer/"

ACTIVITY = {
    "type": "message",
    "id": "1700000000001",
    "channelId": "msteams",
    "serviceUrl": SERVICE_URL,
    "from": {"id": "29:alice", "name": "Alice"},
    "recipient": {"id": "28:bot", "name": "Bot"},
    "conversation": {"id": "a:personal", "conversationType": "personal"},
    "text": "hello",
}

JSON = {"content-type": "application/json"}


def configured(**members: Any) -> TeamsConfig:
    return TeamsConfig(app_id="app-1", app_password="placeholder-not-a-secret", **members)


class OriginalActivityTests(unittest.TestCase):
    def test_keeps_uninterpreted_fields_without_rounding_or_aliasing(self) -> None:
        size = 123456789012345678901
        attachment = {"size": size}
        activity = {**ACTIVITY, "attachments": [attachment]}
        (message,) = parse_teams_webhook(activity, "teams")
        self.assertEqual(message.raw_payload, activity)
        attachment["size"] = 0
        self.assertEqual(message.raw_payload, {**ACTIVITY, "attachments": [{"size": size}]})


class RecordingStore(InMemoryConversationReferenceStore):
    """A host's own store, which records what the provider asks of it."""

    def __init__(self) -> None:
        super().__init__()
        self.asked: list[tuple[str, str]] = []

    def __bool__(self) -> bool:
        # An empty host store can be false until the first activity arrives.
        return bool(self.asked)

    async def save(self, conversation_id: str, reference: dict[str, Any]) -> None:
        self.asked.append(("save", conversation_id))
        await super().save(conversation_id, reference)

    async def get(self, conversation_id: str) -> dict[str, Any] | None:
        self.asked.append(("get", conversation_id))
        return await super().get(conversation_id)


class ConversationStoreTests(unittest.IsolatedAsyncioTestCase):
    async def test_another_sender_cannot_inherit_the_previous_email(self) -> None:
        store = InMemoryConversationReferenceStore()
        await store.save_with_user_info("group", {}, aad_id="one", email="one@example.org")
        await store.save_with_user_info("group", {}, aad_id="one")
        self.assertEqual(await store.get_email_by_sender("group", "one"), "one@example.org")

        await store.save_with_user_info("group", {}, aad_id="two")
        self.assertIsNone(await store.get_email_by_sender("group", "two"))
        self.assertIsNone(await store.get_by_email("one@example.org"))
        await store.save_with_user_info("group", {}, aad_id="two", email="two@example.org")
        self.assertEqual(await store.get_email_by_sender("group", "two"), "two@example.org")

    async def test_default_store_keeps_a_sender_and_updates_the_reference(self) -> None:
        provider = BotFrameworkTeams(configured())
        self.addAsyncCleanup(provider.close)
        store = provider.conversation_store
        self.assertIsInstance(store, ConversationReferenceStore)
        self.assertIsInstance(store, InMemoryConversationReferenceStore)
        self.assertEqual(await store.list_all(), {})
        self.assertIsNone(await store.get("missing"))
        await store.save_with_user_info("chat", {"id": "a"}, aad_id="sender")
        await store.save_with_user_info("chat", {"id": "b"}, email="a@example.org")
        self.assertIsNone(await store.get_email_by_sender("chat", "someone-else"))
        self.assertEqual(await store.get_email_by_sender("chat", "sender"), "a@example.org")
        self.assertEqual(
            await store.get_by_email("a@example.org"),
            {"conversation_id": "chat", "reference": {"id": "b"}},
        )
        await store.save("second", {"id": "c"})
        await store.save("second", {"id": "d"})
        snapshot = await store.list_all()
        self.assertEqual(snapshot, {"chat": {"id": "b"}, "second": {"id": "d"}})
        snapshot.clear()
        self.assertEqual(await store.get("second"), {"id": "d"})
        await store.delete("chat")
        await store.delete("chat")
        self.assertIsNone(await store.get("chat"))
        self.assertIsNone(await store.get_by_email("a@example.org"))
        self.assertIsNone(await store.get_email_by_sender("chat", "sender"))

    def test_member_accepts_an_anonymous_meeting_guest(self) -> None:
        member = TeamsMember("guest", None, "Guest", None, None, "guest")
        self.assertIsNone(member.aad_object_id)
        self.assertEqual(member.teams_user_id, "guest")


class TheHostsStoreTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_reference_is_kept_and_read_in_the_store_given(self) -> None:
        store = RecordingStore()
        provider = BotFrameworkTeams(configured(), conversation_store=store)
        self.assertIs(provider.conversation_store, store)
        await provider.save_conversation_reference(ACTIVITY)
        async with Fake() as fake:
            built = provider._config
            provider._native = _native._teams_replaying(
                "botframework",
                built.model_dump_json(),
                secrets_of(built),
                "127.0.0.1",
                fake.port,
                0.0,
            )
            fake.answer(
                Whole(
                    200,
                    JSON,
                    json.dumps(
                        {
                            "token_endpoint": "https://login.microsoftonline.com/t/oauth2/v2.0/token",
                            "authorization_endpoint": "x",
                        }
                    ).encode(),
                ),
                Whole(
                    200,
                    JSON,
                    json.dumps({"access_token": "bot-token", "expires_in": 3599}).encode(),
                ),
                Whole(200, JSON, json.dumps({"id": "reply-1"}).encode()),
            )
            result = await provider.send(_event({"type": "text", "body": "hi"}), "a:personal")
            await provider.close()
        self.assertEqual((result.success, result.provider_message_id), (True, "reply-1"))
        self.assertEqual(store.asked, [("save", "a:personal"), ("get", "a:personal")])

    async def test_a_conversation_never_kept_is_no_send(self) -> None:
        provider = BotFrameworkTeams(configured())
        result = await provider.send(_event({"type": "text", "body": "hi"}), "a:unknown")
        self.assertEqual(
            (result.success, result.error, result.metadata),
            (
                False,
                "no_conversation_reference",
                {"conversation_id": "a:unknown", "retryable": False},
            ),
        )
        await provider.close()


class AClosedProviderTests(unittest.IsolatedAsyncioTestCase):
    async def test_what_reads_the_store_or_reaches_microsoft_raises(self) -> None:
        provider = BotFrameworkTeams(configured())
        await provider.close()
        calls = [
            provider.send(_event({"type": "text", "body": "hi"}), "a:personal"),
            provider.create_personal_conversation(SERVICE_URL, "29:carol"),
            provider.create_channel_conversation(SERVICE_URL, "19:c@thread.tacv2"),
            provider.get_member(ACTIVITY, "29:alice"),
            provider.list_members(ACTIVITY),
        ]
        for call in calls:
            with self.assertRaisesRegex(RuntimeError, "BotFrameworkTeamsProvider has been closed"):
                await call
        with self.assertRaisesRegex(RuntimeError, "has been closed"):
            _ = provider.conversation_store


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    async def test_roomkit_s_configuration_builds_the_provider(self) -> None:
        provider = BotFrameworkTeams(
            RoomKitTeamsConfig(app_id="app-1", app_password="placeholder-not-a-secret")
        )
        self.assertEqual(provider.name, "BotFrameworkTeamsProvider")
        await provider.close()

    def test_the_configuration_hides_its_secrets(self) -> None:
        shown = repr(configured())
        self.assertNotIn("not-a-secret", shown)

    def test_a_configuration_of_both_modes_is_refused_in_roomkit_s_words(self) -> None:
        with self.assertRaisesRegex(ValueError, "Cannot specify both app_password and certificate"):
            configured(certificate_thumbprint="AB", certificate_private_key="key")


if __name__ == "__main__":
    unittest.main()
