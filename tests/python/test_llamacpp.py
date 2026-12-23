"""The managed server's public Python lifecycle, with no model or external service."""

from __future__ import annotations

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from roomkit.providers.ai import AIContext, AIMessage
from roomkit.providers.llamacpp import LlamaCppConfig as ReferenceConfig
from roomkit_providers.llm.llamacpp import LlamaCpp, LlamaCppConfig

SERVER = """
import json, os, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        data = {"status": "ok"} if self.path == "/health" else {"data": [{"id": "local"}]}
        self.reply(data)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        content = json.dumps(request.get("reasoning_budget_tokens"))
        message = {"role": "assistant", "content": content}
        self.reply({"choices": [{"index": 0, "message": message, "finish_reason": "stop"}]})

    def reply(self, data):
        reply = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)

args = sys.argv[1:]
Path(args[args.index("--record") + 1]).write_text(json.dumps({
    "args": args, "libraries": os.environ.get("LD_LIBRARY_PATH"),
    "inherited_original": "LD_LIBRARY_PATH_ORIG" in os.environ,
}))
HTTPServer(("127.0.0.1", int(args[args.index("--port") + 1])), Handler).serve_forever()
"""


class ManagedTests(unittest.IsolatedAsyncioTestCase):
    @unittest.skipUnless(os.name == "posix", "the stand-in executable uses a shebang")
    async def test_load_once_and_list_the_served_model(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "server"
            binary.write_text(f"#!{sys.executable}\n{SERVER}")
            binary.chmod(0o700)
            gguf = root / "example.gguf"
            gguf.touch()
            record = root / "launch"
            config = ReferenceConfig(
                model=str(gguf), binary=str(binary), extra_args=["--record", str(record)]
            )
            with (
                patch.object(sys, "frozen", True, create=True),
                patch.object(sys, "_MEIPASS", str(root / "bundle"), create=True),
            ):
                provider = LlamaCpp(config)
            self.assertTrue(provider.base_url.startswith("http://127.0.0.1:"))
            self.assertEqual(provider.available_models(), [])
            self.assertFalse(record.exists())
            try:
                with patch.dict(
                    os.environ,
                    {"LD_LIBRARY_PATH": str(root / "bundle"), "LD_LIBRARY_PATH_ORIG": str(root)},
                ):
                    await provider.start()
                launched = json.loads(record.read_text())
                self.assertIn(str(gguf), launched["args"])
                self.assertEqual(launched["libraries"], str(root))
                self.assertFalse(launched["inherited_original"])
                self.assertEqual([m.id for m in await provider.list_models()], ["local"])
                for budget in (1024, None):
                    reply = await provider.generate(
                        AIContext(
                            messages=[AIMessage(role="user", content="Hello")],
                            max_tokens=4096,
                            thinking_budget=budget,
                        )
                    )
                    self.assertEqual(json.loads(reply.content), budget)
            finally:
                await provider.close()

    def test_only_the_variant_is_validated_by_the_native_reader(self) -> None:
        from pydantic import ValidationError

        with self.assertRaises(ValidationError) as error:
            LlamaCppConfig(model="local", variant="invalid")
        self.assertEqual(error.exception.errors()[0]["loc"], ("variant",))
        for field, number in [("context_size", 2**32), ("timeout", 1e-12)]:
            values = {"model": "local", field: number}
            self.assertEqual(
                LlamaCppConfig(**values).model_dump(),
                ReferenceConfig(**values, max_tokens=4096).model_dump(),
            )

    def test_configuration_matches_the_reference(self) -> None:
        # Reasoning spends the reply limit too, so the default is above the SDK's 1024.
        self.assertEqual(
            LlamaCppConfig(model="local").model_dump(),
            ReferenceConfig(model="local", max_tokens=4096).model_dump(),
        )
        for values in ({"model": " "}, {"model": "local", "variant": "missing"}):
            with self.assertRaises(ValueError):
                LlamaCppConfig(**values)
