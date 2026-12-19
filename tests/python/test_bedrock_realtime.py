"""Exercise the installed Sonic factory without connecting to AWS."""

from unittest import IsolatedAsyncioTestCase

from roomkit.providers.ai import ProviderError
from roomkit.voice import VoiceSession
from roomkit.voice.realtime import RealtimeVoiceProvider
from roomkit_providers.realtime.bedrock import NovaSonicConfig, NovaSonicProvider


def config(**options):
    return NovaSonicConfig(access_key_id="test-access", secret_access_key="test-secret", **options)


class BedrockRealtime(IsolatedAsyncioTestCase):
    async def test_factory_and_offline_catalog(self):
        settings = config(session_token="test-token", region="us-west-2")
        self.assertEqual(settings.model_dump(), {"region": "us-west-2"})
        provider = NovaSonicProvider(settings)
        self.addAsyncCleanup(provider.close)
        for secret in ("test-access", "test-secret", "test-token"):
            self.assertNotIn(secret, f"{settings!r} {provider!r} {settings.model_dump_json()}")
        self.assertIsInstance(provider, RealtimeVoiceProvider)
        self.assertEqual(provider.model_name, "amazon.nova-2-5-sonic")
        self.assertEqual(provider.available_models()[0].id, provider.model_name)
        self.assertEqual(
            {v.id for v in provider.available_voices() if v.language == "fr-FR"},
            {"ambre", "florian"},
        )
        self.assertTrue(provider.supports_tools)
        self.assertFalse(provider.supports_mid_session_reconfigure)

    async def test_validation_precedes_any_aws_request(self):
        with self.assertRaisesRegex(ValueError, "region"):
            NovaSonicProvider(config(region="https://invalid.test"))
        with self.assertRaisesRegex(ValueError, "credentials"):
            NovaSonicProvider(config(session_token=""))
        provider = NovaSonicProvider(config())
        self.addAsyncCleanup(provider.close)
        for options, message in (
            ({"server_vad": False}, "server VAD"),
            ({"input_sample_rate": 44100}, "PCM16"),
            ({"output_sample_rate": 48000}, "PCM16"),
            ({"provider_config": {"endpointing_sensitivity": "unknown"}}, "sensitivity"),
        ):
            with self.subTest(options=options), self.assertRaisesRegex(ProviderError, message):
                await provider.connect(VoiceSession("s", "room", "caller", "voice"), **options)
