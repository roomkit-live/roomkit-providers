"""Check the pin updater against the actual archive layout without network access."""

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import update_llamacpp_build as updater


class BuildPins(unittest.TestCase):
    def setUp(self) -> None:
        self.pins = json.loads(updater.TARGET.read_text())
        self.release = {
            "tag_name": self.pins["build"],
            "assets": [
                {"name": name, "digest": "sha256:" + digest}
                for archives in self.pins["variants"].values()
                for name, digest in archives
            ],
        }

    def test_pinned_release_round_trips_including_cuda_runtimes(self) -> None:
        self.assertEqual(updater.manifest(self.release), self.pins)

    def test_incomplete_or_ambiguous_release_is_refused(self) -> None:
        assets = self.release["assets"]
        for replacement in ([], [assets[0], assets[0]], [dict(assets[0], digest="sha256:abc")]):
            with self.subTest(replacement=replacement), self.assertRaises(SystemExit):
                updater.manifest(dict(self.release, assets=replacement + assets[1:]))

    def test_cuda_runtime_must_match_the_archive(self) -> None:
        runtime = next(a for a in self.release["assets"] if a["name"].startswith("cudart-"))
        runtime["name"] = runtime["name"].replace("cuda-", "cuda-99.")
        with self.assertRaisesRegex(SystemExit, "CUDA runtime"):
            updater.manifest(self.release)

    def test_incomplete_release_leaves_existing_file_intact(self) -> None:
        with TemporaryDirectory() as directory:
            target = Path(directory) / "builds.json"
            target.write_text("previous manifest")
            self.release["assets"].pop()
            with (
                patch.object(updater, "TARGET", target),
                patch.object(updater, "_get", return_value=self.release),
                patch("sys.argv", ["update_llamacpp_build.py"]),
                self.assertRaises(SystemExit),
            ):
                updater.main()
            self.assertEqual(target.read_text(), "previous manifest")

    def test_stable_tag_resolves_to_a_numbered_build(self) -> None:
        stable = {"tag_name": "v1.0.0", "assets": [{"name": "nightly-tag.txt"}]}
        with (
            patch.object(updater, "_get", side_effect=[stable, self.release]) as api,
            patch.object(updater, "_text", return_value=self.pins["build"]),
        ):
            self.assertEqual(updater.release("v1.0.0"), self.release)
        api.assert_called_with(f"{updater.API}/tags/{self.pins['build']}")

    def test_rejects_unexpected_tags_before_accessing_the_network(self) -> None:
        with patch.object(updater, "_get") as api, self.assertRaises(SystemExit):
            updater.release("../../other")
        api.assert_not_called()
