"""The recorded email cases replayed through the package's email providers.

Each case of ``python_<vendor>_email_cases.json``, captured on RoomKit's own
email provider of the vendor, is asked of the package's provider as
RoomKit's ``EmailChannel`` asks it, against a local fake of the endpoint:
the request sent, the result or the error given and the measures written
are Python's, as the Rust replay finds them.
"""

from __future__ import annotations

import unittest

from email_replay import EmailReplays, _event, every_case, made_wrong
from fake_endpoint import Fake
from replay_cases import reply_of
from roomkit.providers.elasticemail import ElasticEmailConfig as RoomKitElasticEmailConfig
from roomkit.providers.sendgrid import SendGridConfig as RoomKitSendGridConfig
from roomkit_providers.email.elasticemail import ElasticEmail, ElasticEmailConfig
from roomkit_providers.email.sendgrid import SendGrid, SendGridConfig

# As the Rust replays name them: the client's words of a connection that
# failed, and the key a refusal repeats handed on without it.
TRANSPORT_AND_KEY = {
    "refused": ["the result"],
    "lost_midway": ["the result"],
    "a_refusal_that_repeats_the_key": ["the result"],
}
# A data: URI not marked base64, which the pinned roomkit-rs cannot read:
# refused, where Python attaches its bytes (RMK-2458).
NOT_BASE64 = {
    name: ["0 requests sent", "the measures", "the result"]
    for name in (
        "a_data_uri_of_percent_encoded_text",
        "a_data_uri_of_text_that_also_reads_as_base64",
    )
}
SENDGRID = EmailReplays(
    vendor="sendgrid",
    provider=SendGrid,
    config=SendGridConfig,
    named={**TRANSPORT_AND_KEY, **NOT_BASE64},
)
# And the answers of success Python's own reader raises on.
READER = [
    "a_transaction_that_is_no_text",
    "data_that_is_null",
    "data_that_is_a_list",
    "a_refusal_whose_error_is_no_text",
    "an_answer_that_is_a_list",
    "an_answer_that_is_no_json",
    "an_empty_answer",
]
ELASTICEMAIL = EmailReplays(
    vendor="elasticemail",
    provider=ElasticEmail,
    config=ElasticEmailConfig,
    named={**TRANSPORT_AND_KEY, **NOT_BASE64, **{name: ["a "] for name in READER}},
)


class EveryCaseReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_sendgrid(self) -> None:
        counts, wrong = await every_case(SENDGRID)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 73, "named": 5})

    async def test_elastic_email(self) -> None:
        counts, wrong = await every_case(ELASTICEMAIL)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 60, "named": 12})


class TheReplayComparesWhatItSays(unittest.IsolatedAsyncioTestCase):
    """Each wrong made in what was replayed is found."""

    async def test_a_result_otherwise(self) -> None:
        def another(replayed: object) -> None:
            replayed.result["provider_message_id"] = "another"  # type: ignore[attr-defined]

        found = await made_wrong(SENDGRID, "a_text_message", another)
        self.assertTrue(any(said.startswith("the result") for said in found), found)

    async def test_a_measure_less(self) -> None:
        def fewer(replayed: object) -> None:
            replayed.measures.pop()  # type: ignore[attr-defined]

        found = await made_wrong(ELASTICEMAIL, "a_text_message", fewer)
        self.assertTrue(any(said.startswith("the measures") for said in found), found)

    async def test_a_request_otherwise(self) -> None:
        def unsent(replayed: object) -> None:
            replayed.seen.clear()  # type: ignore[attr-defined]

        found = await made_wrong(SENDGRID, "a_subject", unsent)
        self.assertTrue(any("requests sent" in said for said in found), found)


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration of the vendor builds the provider: it
    # sends what the package's configuration sends, to the endpoint read
    # the same way, and gives the same result.
    async def test_roomkit_s_configuration_sends_as_the_package_s(self) -> None:
        for replays, roomkit in (
            (SENDGRID, RoomKitSendGridConfig),
            (ELASTICEMAIL, RoomKitElasticEmailConfig),
        ):
            case = next(c for c in replays.fixture()["cases"] if c["name"] == "a_text_message")
            asked = case["request"]
            sent = []
            for config in (replays.config, roomkit):
                async with Fake() as fake:
                    base_url = f"http://127.0.0.1:{fake.port}/send/"
                    provider = replays.provider(config(**case["config"], base_url=base_url))
                    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
                    result = await provider.send(
                        _event(asked["content"]),
                        asked["to"],
                        from_=asked["from_"],
                        subject=asked["subject"],
                    )
                    await provider.close()
                    await fake.served()
                    seen = [(seen.method, seen.target, seen.body) for seen in fake.seen]
                    sent.append((result, seen))
            with self.subTest(vendor=replays.vendor):
                self.assertEqual(sent[0], sent[1])
                self.assertEqual([target for _, target, _ in sent[1][1]], ["/send"])
                self.assertTrue(sent[1][0].success)


if __name__ == "__main__":
    unittest.main()
