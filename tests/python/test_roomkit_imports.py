"""What the package takes of RoomKit: names from RoomKit's public packages
alone, and copies, held to RoomKit's, of the rules no package lists.

A name of RoomKit is public when the ``__all__`` of ``roomkit`` or of one of
its packages lists it, imported from that package. A module path is RoomKit's
own and may move: ``roomkit.providers.utils`` lost names a release of the
package imported from it.
"""

from __future__ import annotations

import ast
import importlib
import tempfile
import unittest
from pathlib import Path

import roomkit_providers
from roomkit.models import (
    AudioContent,
    ChannelType,
    CompositeContent,
    DeleteContent,
    EditContent,
    EventSource,
    LocationContent,
    MediaContent,
    RichContent,
    RoomEvent,
    SystemContent,
    TemplateContent,
    TextContent,
    ToolCallContent,
    VideoContent,
)
from roomkit.providers import utils as roomkit_utils
from roomkit_copies import definitions
from roomkit_providers import _event_text

PACKAGE = Path(roomkit_providers.__file__).resolve().parent


def roomkit_imports(root: Path) -> set[tuple[str, str, str]]:
    """Each import of RoomKit in the sources under ``root``: the file, the
    module, and the name taken from it, none for ``import roomkit.x``."""
    found = set()
    for path in sorted(root.rglob("*.py*")):
        if path.suffix not in (".py", ".pyi"):
            continue
        source = path.relative_to(root).as_posix()
        tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
        for node in ast.walk(tree):
            if isinstance(node, ast.ImportFrom) and node.level == 0 and of_roomkit(node.module):
                found.update((source, node.module, alias.name) for alias in node.names)
            elif isinstance(node, ast.Import):
                found.update(
                    (source, alias.name, "") for alias in node.names if of_roomkit(alias.name)
                )
    return found


def of_roomkit(module: str | None) -> bool:
    return module is not None and (module == "roomkit" or module.startswith("roomkit."))


def not_public(module: str, name: str) -> bool:
    """Whether ``name``, taken from ``module``, is no public name of RoomKit:
    the module is no package, or its ``__all__`` does not list the name."""
    imported = importlib.import_module(module)
    if not hasattr(imported, "__path__"):
        return True
    return bool(name) and name not in getattr(imported, "__all__", ())


def module_paths(root: Path) -> list[tuple[str, str, str]]:
    """The imports under ``root`` of a RoomKit name not from a package that
    lists it."""
    return sorted(each for each in roomkit_imports(root) if not_public(each[1], each[2]))


class PublicPackagesTests(unittest.TestCase):
    def test_the_package_takes_roomkit_names_from_public_packages_alone(self) -> None:
        self.assertEqual(module_paths(PACKAGE), [])

    def test_a_module_path_is_found(self) -> None:
        """A name from a module, from a package that does not list it, or a
        module imported whole, is found; a name its package lists is not."""
        sources = {
            "a.py": "from roomkit.models.event import RoomEvent\n",
            "b/c.py": "from roomkit.providers.utils import extract_event_text\n",
            "d.pyi": "import roomkit.models.event\n",
            "e.py": "def f():\n    from roomkit.models import RoomEvent, extract_text\n",
            "f.py": "from roomkit.models import RoomEvent\nimport roomkit.models\n",
        }
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name, source in sources.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(source, encoding="utf-8")
            found = module_paths(root)
        expected = [
            ("a.py", "roomkit.models.event", "RoomEvent"),
            ("b/c.py", "roomkit.providers.utils", "extract_event_text"),
            ("d.pyi", "roomkit.models.event", ""),
            ("e.py", "roomkit.models", "extract_text"),
        ]
        self.assertEqual(found, expected)


class EventTextTests(unittest.TestCase):
    def test_the_copy_is_roomkit_s_code(self) -> None:
        """The copy's code is RoomKit's, name by name, docstrings left out:
        a change of RoomKit's rule turns this red, whichever content it
        concerns, as a change of the copy does."""
        ours, theirs = definitions(_event_text), definitions(roomkit_utils)
        self.assertIn("extract_event_text", ours)
        for name, code in ours.items():
            with self.subTest(name=name):
                self.assertEqual(code, theirs.get(name), f"{name} is not RoomKit's")

    def test_the_copy_reads_each_content_as_roomkit_s_transports(self) -> None:
        media = MediaContent(url="https://x.example/a.png", mime_type="image/png")
        contents = [
            TextContent(body="hello"),
            TextContent(body=""),
            RichContent(body="**hi**"),
            SystemContent(body="joined", code="join"),
            TemplateContent(template_id="welcome"),
            TemplateContent(template_id="welcome", body="Welcome, Ada"),
            media,
            LocationContent(latitude=45.5, longitude=-73.6, label="Montréal"),
            AudioContent(url="https://x.example/a.ogg", transcript="hello"),
            VideoContent(url="https://x.example/a.mp4"),
            CompositeContent(parts=[TextContent(body="compare"), media]),
            EditContent(target_event_id="e1", new_content=TextContent(body="edited")),
            DeleteContent(target_event_id="e1"),
            ToolCallContent(tool_name="lookup", tool_id="t1"),
        ]
        source = EventSource(channel_id="ch1", channel_type=ChannelType.SMS)
        for content in contents:
            event = RoomEvent(room_id="room-1", source=source, content=content)
            with self.subTest(content=content):
                self.assertEqual(
                    _event_text.extract_event_text(event), roomkit_utils.extract_event_text(event)
                )
