"""Run the Rust worker protocol with a local in-memory stand-in for DuplexKit."""

import asyncio
import tempfile
import unittest
from pathlib import Path

from roomkit.providers.ai import ProviderError
from roomkit_providers.realtime.duplex_cpp import DuplexCppEngine

_DRIVER = """
import time

class StreamingKVBrain:
    def __init__(self, **config):
        self.overlap_active = False
    def reset_session(self, persona_prompt):
        self.prefix = persona_prompt
    def turn_push_probe(self, text):
        self.text = text
    def turn_speak_stream(self, **kwargs):
        if self.text == 'block':
            time.sleep(10)
        if self.text == 'crash':
            raise ValueError('sensitive')
        yield dict(event='done', text=self.prefix + self.text)
    def overlap_begin(self, **kwargs):
        self.overlap_active = True
        self.heard = kwargs["ai_spoken"]
    def overlap_push_probe(self, text):
        return {'action': 'YIELD' if self.heard else 'HOLD'}
    def overlap_end(self):
        self.overlap_active = False
    def turn_sync_interrupt(self, action, spoken_text):
        self.prefix = spoken_text
        return {'ok': True}
    def close(self):
        pass
"""


class EngineTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.kit = Path(tmp.name)
        driver = self.kit / "duplex_kit/llm/streaming_kv_brain.py"
        driver.parent.mkdir(parents=True)
        driver.write_text(_DRIVER)
        self.engine = DuplexCppEngine(driver, driver, self.kit)
        self.addAsyncCleanup(self.engine.close)

    async def test_lifecycle_and_sync(self):
        request = self.engine.request
        with self.assertRaises(ProviderError):
            await request("answer", "before reset")
        await request("reset", "À ")
        await request("preview", "dix")
        self.assertEqual(await request("answer", "onze."), "À onze.")
        with self.assertRaises(ProviderError):
            await request("sync", "À dix")
        self.assertEqual(await request("overlap", "attends", heard="", rest="À onze."), "HOLD")
        self.assertEqual(await request("overlap", "stop", heard="À", rest=" onze."), "YIELD")
        await request("end_overlap")
        await request("sync", "À")
        with self.assertRaises(ProviderError):
            await request("sync", "À")
        self.assertEqual(await request("answer", " toi"), "À toi")
        await self.engine.close()
        await self.engine.close()
        await request("reset", "")
        self.assertEqual(await request("answer", "nouveau"), "nouveau")

    async def test_driver_failure_is_redacted(self):
        await self.engine.request("reset")
        with self.assertRaises(ProviderError) as error:
            await self.engine.request("answer", "crash")
        self.assertNotIn("sensitive", str(error.exception))
        with self.assertRaises(ProviderError):
            await self.engine.request("answer", "lost state")

    async def test_cancel_cannot_deliver_a_stale_answer(self):
        await self.engine.request("reset")
        with self.assertRaises(TimeoutError):
            await asyncio.wait_for(self.engine.request("answer", "block"), 0.12)
        await asyncio.wait_for(self.engine.request("reset", "new"), 2)
        self.assertEqual(await self.engine.request("answer", "!"), "new!")

    def test_missing_assets(self):
        with self.assertRaises(ValueError):
            DuplexCppEngine("missing", "missing", self.kit)
