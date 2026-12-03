"""The embedded provider's configuration, platform check and lazy startup."""

import asyncio
import platform
import sys
import tempfile
import unittest
from pathlib import Path

from roomkit.providers.ai import AIContext, AITool, ProviderError
from roomkit_providers.llm.uzu import Uzu, UzuConfig


class UzuTests(unittest.IsolatedAsyncioTestCase):
    def test_model_selection(self) -> None:
        self.assertIn(UzuConfig().model, [model.id for model in Uzu.available_models()])
        for values in ({"model": "  "}, {"max_tokens": 0}, {"cache_dir": ""}):
            with self.assertRaises(ValueError):
                UzuConfig(**values)

    async def test_startup_is_lazy_and_unsupported_hosts_fail_at_construction(self) -> None:
        supported = (
            sys.platform == "darwin"
            and platform.machine() == "arm64"
            and tuple(map(int, platform.mac_ver()[0].split(".")[:2])) >= (26, 4)
        )
        with tempfile.TemporaryDirectory() as directory:
            cache = Path(directory, "models")
            config = UzuConfig(cache_dir=str(cache))
            if supported:
                provider = Uzu(config)
                self.assertEqual(provider.model_name, config.model)
                self.assertTrue(provider.supports_structured_streaming)
                try:
                    tool = AITool(name="test", description="test", parameters={})
                    with self.assertRaisesRegex(ProviderError, "without tools"):
                        await provider.generate(AIContext(tools=[tool]))
                finally:
                    await provider.close()
                with self.assertRaisesRegex(ProviderError, "closed"):
                    await provider.generate(AIContext())
            else:
                with self.assertRaisesRegex(ProviderError, "Apple Silicon"):
                    Uzu(config)
            self.assertFalse(await asyncio.to_thread(cache.exists))
