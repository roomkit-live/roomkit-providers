"""Offline regressions for comparison with a sanitized vendor capture."""

import runpy
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "scripts/compare_openai_live_capture.py"
compare = runpy.run_path(str(SCRIPT))["compare"]


class ClientMessageTest(unittest.TestCase):
    def test_omitted_client_identifiers(self) -> None:
        examples = [
            (
                "hosted",
                "hosted_tool_result",
                {
                    "type": "response.item.create",
                    "item": {"type": "function_call_output", "call_id": "id_1"},
                },
                {"type": "response.item.create", "item": {"type": "function_call_output"}},
            ),
            (
                "integrator",
                "integrator_delegation",
                {"type": "session.commentary.append", "delegation_id": "id_1"},
                {"type": "session.commentary.append"},
            ),
        ]
        for mode, case, actual, expected in examples:
            with self.subTest(mode=mode):
                provenance = {"roomkit_commit": "test", "tokenizer": "utf8-bytes"}
                capture = {
                    **provenance,
                    "mode": mode,
                    "source": "vendor",
                    "frames": [{"direction": "client", "event": actual}],
                }
                fixture = {
                    **provenance,
                    "source": "loopback",
                    "cases": [
                        {"name": case, "frames": [{"direction": "client", "event": expected}]}
                    ],
                }
                with self.assertRaisesRegex(ValueError, "no ordered match"):
                    compare(capture, fixture)


if __name__ == "__main__":
    unittest.main()
