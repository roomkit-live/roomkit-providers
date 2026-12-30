"""The last SDK compatibility cases, exercised through the native package."""

from __future__ import annotations

import unittest
from datetime import datetime

from pydantic import ValidationError
from roomkit_providers.image.azure import AzureImageConfig
from roomkit_providers.llm.azure import AzureAIConfig
from roomkit_providers.llm.vllm import VLLMConfig
from roomkit_providers.sms import extract_sms_meta as native_meta
from roomkit_providers.sms.compat import extract_sinch_meta, extract_sms_meta
from roomkit_providers.sms.sinch import SinchConfig
from roomkit_providers.telegram.botapi import parse_telegram_webhook


class TransitionTests(unittest.TestCase):
    def test_azure_refuses_invalid_authorities_without_echoing_credentials(self) -> None:
        for config in (AzureAIConfig, AzureImageConfig):
            with (
                self.subTest(config=config),
                self.assertRaisesRegex(ValidationError, "NFKC") as err,
            ):
                config(
                    api_key="unused",
                    model="model",
                    azure_endpoint="https://user:private\uff20word@example.test",
                )
            self.assertNotIn("private", str(err.exception))

    def test_webhook_payloads_other_than_objects_are_not_messages(self) -> None:
        for data in (None, [], False, "message", 1):
            with self.subTest(data=data):
                self.assertEqual(parse_telegram_webhook(data, "inbox"), [])

    def test_sms_readers_preserve_original_time_and_payload(self) -> None:
        for stamp in ("2026-01-25T12:00:00.123456+02:00", "2026-01-25T12:00:00"):
            payload = {"from": "sender", "body": "test", "received_at": stamp, "audit": 10**30}
            self.assertEqual(native_meta("sinch", payload).timestamp.utcoffset().total_seconds(), 0)
            for meta in (extract_sms_meta("SINCH", payload), extract_sinch_meta(payload)):
                self.assertIs(meta.raw, payload)
                self.assertEqual(
                    meta.timestamp.isoformat(), datetime.fromisoformat(stamp).isoformat()
                )

    def test_settings_expose_derived_values_without_extra_wire_fields(self) -> None:
        local = VLLMConfig(model="test", top_k=0, min_p=0, enable_thinking=False)
        self.assertEqual(local.sampling_body(), {"top_k": 0, "min_p": 0})
        self.assertEqual(local.chat_template_kwargs(), {"enable_thinking": False})
        sms = SinchConfig(service_plan_id="plan", api_token="unused", from_number="sender")
        self.assertEqual(sms.api_url, "https://us.sms.api.sinch.com/xms/v1/plan/batches")
        self.assertNotIn("api_url", sms.model_dump())
