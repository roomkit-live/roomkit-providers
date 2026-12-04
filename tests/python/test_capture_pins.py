"""The check a capture makes of its interpreter (``scripts/capture_pins.py``)."""

import runpy
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "scripts/capture_pins.py"
installed = runpy.run_path(str(SCRIPT))["installed"]


def distribution(directory: str, name: str, version: str) -> None:
    """A distribution of ``name`` at ``version`` in ``directory``, as an
    installer leaves its metadata."""
    info = Path(directory) / f"{name}-{version}.dist-info"
    info.mkdir()
    (info / "METADATA").write_text(f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n")


class InstalledTest(unittest.TestCase):
    def test_a_distribution_on_the_path_once_is_read(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            distribution(directory, "websockets", "17.4")
            have = installed([directory])
        self.assertEqual(have["websockets"], "17.4")

    def test_a_distribution_on_the_path_twice_is_refused(self) -> None:
        # Python imports the first, which a directory put before the
        # environment's own (PYTHONPATH) can hold at another version.
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            distribution(first, "websockets", "16.1.1")
            distribution(second, "websockets", "17.4")
            with self.assertRaises(SystemExit) as refused:
                installed([first, second])
        said = str(refused.exception)
        self.assertIn("websockets", said)
        self.assertIn(first, said)
        self.assertIn(second, said)


if __name__ == "__main__":
    unittest.main()
