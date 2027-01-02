"""The criterion the package is built to: adding a provider changes nothing
of what every provider shares.

What is shared holds no vendor's name, and reads no class's name to tell one
provider from another: the package's own modules and those of each kind
that are not a vendor's, the binding's modules outside its vendors, and the
tests of the shared part. A vendor is known by its module, in the package
and in the binding, which hold the same ones. A vendor's module states what
is its own and enters the native module nowhere: every entry is the shared
part's, with what guards it.

What these tests hold: no shared file names a vendor, however the name is
written, nor reads the name of a class; a vendor's module of the package is
imports and class statements of the documented shape, a configuration's
members with their rules and a provider with nothing of its own, so that it
overrides nothing shared and changes nothing shared as it is imported:

- it imports names from a short list, and no module whole: the two shared
  classes, names of `typing`, of `collections.abc` and of pydantic,
  RoomKit's configuration of the same provider, and, for an SMS, an RCS or
  a Messenger vendor, the shared makers of a webhook's readers its kind has;
- its classes derive from the two shared classes alone, with the keywords
  those take: an SMS or an RCS provider's also states what it takes of its
  own (`keys=`, `verify=`, and for SMS `mms=`), and a language model's
  provider the members of a request's metadata it reads (`metadata=`), each
  a literal;
- beside them, an SMS, an RCS or a Messenger vendor's module assigns its
  webhook's readers, each a call of a shared maker of literal arguments, the first
  its vendor's name;
- speech settings may include frozen submodels, JSON field serializers
  and read-only derived values. Only data conversion helpers are imported;
- no member and no rule has a name the shared class defines;
- a vendor's module of the binding reads no environment.

What they do not hold, because no search finds it:

- a branch of the shared part on what a provider says of itself when it
  runs (the start of its name, the length of its label), which names no
  vendor and reads no class's name;
- what a member's rule does when it runs with what Python gives every
  function and with what the names it may import lead to;
- what a vendor's module of the binding does beside building its provider.

Those are for the review of a change, and for each provider's own tests,
which run on the same shared code.
"""

from __future__ import annotations

import ast
import json
import re
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = ROOT / "python/roomkit_providers"
BINDING = ROOT / "bindings/python/src"
TESTS = Path(__file__).resolve().parent

# What every provider shares, file by file. A file joins the list when the
# shared part gains one: a provider adds none, and changes none.
SHARED_MODULES = {
    "python/roomkit_providers/voice/_call_media.py",
    "bindings/python/src/av/config.rs",
    "bindings/python/src/av/events.rs",
    "bindings/python/src/av/mod.rs",
    "bindings/python/src/av/realtime.rs",
    "bindings/python/src/av/sip.rs",
    "python/roomkit_providers/tts/_library.py",
    "python/roomkit_providers/local_models/_registry.py",
    "python/roomkit_providers/conference/_config.py",
    "python/roomkit_providers/sources/_http.py",
    "bindings/python/src/telemetry.rs",
    "python/roomkit_providers/telemetry/__init__.py",
    "python/roomkit_providers/telemetry/_otel.py",
    "python/roomkit_providers/telemetry/_pyroscope.py",
    "bindings/python/src/redis.rs",
    "bindings/python/src/redis/events.rs",
    "python/roomkit_providers/orchestration/__init__.py",
    "bindings/python/src/redis/delivery.rs",
    "python/roomkit_providers/delivery/__init__.py",
    "bindings/python/src/redis/turns.rs",
    "python/roomkit_providers/_redis.py",
    "python/roomkit_providers/turns/__init__.py",
    "python/roomkit_providers/turns/_ports.py",
    "python/roomkit_providers/__init__.py",
    "python/roomkit_providers/_declared.py",
    "python/roomkit_providers/_delivery_event.py",
    "python/roomkit_providers/_event_text.py",
    "python/roomkit_providers/_native.pyi",
    "python/roomkit_providers/_process.py",
    "python/roomkit_providers/_unheld.py",
    "python/roomkit_providers/audio_telemetry.py",
    "python/roomkit_providers/pipeline/agc.py",
    "python/roomkit_providers/pipeline/_pcm.py",
    "python/roomkit_providers/pipeline/__init__.py",
    "python/roomkit_providers/knowledge/__init__.py",
    "python/roomkit_providers/store/__init__.py",
    "python/roomkit_providers/store/_errors.py",
    "python/roomkit_providers/store/_lock.py",
    "python/roomkit_providers/store/_pool.py",
    "python/roomkit_providers/store/_postgres.py",
    "python/roomkit_providers/store/_store.py",
    "bindings/python/src/store.rs",
    "bindings/python/src/store/conversation.rs",
    "bindings/python/src/store/filters.rs",
    "bindings/python/src/store/knowledge.rs",
    "bindings/python/src/store/lock.rs",
    "bindings/python/src/store/postgres.rs",
    "bindings/python/src/store/warnings.rs",
    "python/roomkit_providers/realtime/__init__.py",
    "python/roomkit_providers/realtime/_config.py",
    "python/roomkit_providers/realtime/_duplex_alignment.py",
    "python/roomkit_providers/realtime/_duplex_compat.py",
    "python/roomkit_providers/realtime/_duplex_dialogue.py",
    "python/roomkit_providers/realtime/_provider.py",
    "python/roomkit_providers/realtime/_transport.py",
    "python/roomkit_providers/realtime/_url_refusal.py",
    "bindings/python/src/realtime.rs",
    "bindings/python/src/realtime/notifications.rs",
    "bindings/python/src/realtime/parts.rs",
    "python/roomkit_providers/vision/__init__.py",
    "python/roomkit_providers/vision/_config.py",
    "python/roomkit_providers/vision/_provider.py",
    "bindings/python/src/vision.rs",
    "bindings/python/src/remote_vision.rs",
    "python/roomkit_providers/tts/__init__.py",
    "python/roomkit_providers/tts/_config.py",
    "python/roomkit_providers/tts/_provider.py",
    "python/roomkit_providers/classifiers/__init__.py",
    "python/roomkit_providers/classifiers/_config.py",
    "python/roomkit_providers/classifiers/_provider.py",
    "bindings/python/src/classifier.rs",
    "python/roomkit_providers/media/__init__.py",
    "python/roomkit_providers/media/_config.py",
    "python/roomkit_providers/media/_provider.py",
    "python/roomkit_providers/stt/__init__.py",
    "python/roomkit_providers/stt/_config.py",
    "python/roomkit_providers/stt/_provider.py",
    "python/roomkit_providers/stt/_transcript.py",
    "python/roomkit_providers/llm/__init__.py",
    "python/roomkit_providers/llm/_config.py",
    "python/roomkit_providers/llm/_failure.py",
    "python/roomkit_providers/llm/_provider.py",
    "python/roomkit_providers/llm/_tokens.py",
    "python/roomkit_providers/llm/_transport.py",
    "bindings/python/src/transport.rs",
    "python/roomkit_providers/image/__init__.py",
    "python/roomkit_providers/image/_config.py",
    "python/roomkit_providers/image/_provider.py",
    "python/roomkit_providers/email/__init__.py",
    "python/roomkit_providers/email/_config.py",
    "python/roomkit_providers/email/_provider.py",
    "python/roomkit_providers/sms/__init__.py",
    "python/roomkit_providers/sms/_config.py",
    "python/roomkit_providers/sms/_provider.py",
    "python/roomkit_providers/rcs/__init__.py",
    "python/roomkit_providers/rcs/_config.py",
    "python/roomkit_providers/rcs/_provider.py",
    "python/roomkit_providers/messenger/__init__.py",
    "python/roomkit_providers/messenger/_config.py",
    "python/roomkit_providers/messenger/_provider.py",
    "python/roomkit_providers/telegram/__init__.py",
    "python/roomkit_providers/telegram/_config.py",
    "python/roomkit_providers/telegram/_provider.py",
    "python/roomkit_providers/teams/__init__.py",
    "python/roomkit_providers/teams/_config.py",
    "python/roomkit_providers/teams/_conversation_store.py",
    "python/roomkit_providers/teams/_models.py",
    "python/roomkit_providers/teams/_provider.py",
    "python/roomkit_providers/http/__init__.py",
    "python/roomkit_providers/http/_config.py",
    "python/roomkit_providers/http/_provider.py",
    "python/roomkit_providers/discord/__init__.py",
    "python/roomkit_providers/discord/_config.py",
    "python/roomkit_providers/discord/_message.py",
    "python/roomkit_providers/discord/_provider.py",
    "python/roomkit_providers/buzz/__init__.py",
    "python/roomkit_providers/buzz/_config.py",
    "python/roomkit_providers/buzz/_failure.py",
    "python/roomkit_providers/buzz/_provider.py",
    "python/roomkit_providers/buzz/_url_refusal.py",
    # The linked device and its session serve text, voice and video.
    "python/roomkit_providers/whatsapp/__init__.py",
    "python/roomkit_providers/whatsapp/personal/__init__.py",
    "python/roomkit_providers/whatsapp/personal/_delivery.py",
    "python/roomkit_providers/whatsapp/personal/_messages.py",
    "python/roomkit_providers/whatsapp/personal/_targets.py",
    "python/roomkit_providers/whatsapp/personal/device.py",
    "python/roomkit_providers/whatsapp/personal/text.py",
    "python/roomkit_providers/whatsapp/personal/video.py",
    "python/roomkit_providers/whatsapp/personal/voice.py",
    "bindings/python/src/agc.rs",
    "bindings/python/src/audio_telemetry.rs",
    "bindings/python/src/buzz.rs",
    "bindings/python/src/buzz_vendor.rs",
    "bindings/python/src/discord.rs",
    "bindings/python/src/discord_vendor.rs",
    "bindings/python/src/dynamic.rs",
    "bindings/python/src/email.rs",
    "bindings/python/src/email_vendor.rs",
    "bindings/python/src/errors.rs",
    "bindings/python/src/fork.rs",
    "bindings/python/src/http.rs",
    "bindings/python/src/http_vendor.rs",
    "bindings/python/src/image.rs",
    "bindings/python/src/image_vendor.rs",
    "bindings/python/src/messenger.rs",
    "bindings/python/src/messenger_vendor.rs",
    "bindings/python/src/lib.rs",
    "bindings/python/src/model_library.rs",
    "bindings/python/src/provider.rs",
    "bindings/python/src/rcs.rs",
    "bindings/python/src/rcs_vendor.rs",
    "bindings/python/src/runtime.rs",
    "bindings/python/src/sms.rs",
    "bindings/python/src/sms_vendor.rs",
    "bindings/python/src/stream.rs",
    "bindings/python/src/media.rs",
    "bindings/python/src/stt.rs",
    "bindings/python/src/stt/recording.rs",
    "bindings/python/src/tts.rs",
    "bindings/python/src/tts_input.rs",
    "bindings/python/src/tts_peer.rs",
    "python/roomkit_providers/_speech_runtime.py",
    "python/roomkit_providers/tts/_thread_stream.py",
    "python/roomkit_providers/tts/_audio.py",
    "bindings/python/src/testing.rs",
    "bindings/python/src/testing_image.rs",
    "bindings/python/src/testing_email.rs",
    "bindings/python/src/testing_sms.rs",
    "bindings/python/src/testing_rcs.rs",
    "bindings/python/src/testing_messenger.rs",
    "bindings/python/src/telegram.rs",
    "bindings/python/src/telegram_vendor.rs",
    "bindings/python/src/testing_telegram.rs",
    "bindings/python/src/tokens.rs",
    "bindings/python/src/teams.rs",
    "bindings/python/src/teams_vendor.rs",
    "bindings/python/src/vendor.rs",
    "bindings/python/src/whatsapp_personal.rs",
}
# The tests of the shared part, which run with no vendor.
SHARED_TESTS = {
    "tests/python/test_generic.py",
    "tests/python/test_provider.py",
    "tests/python/test_image_provider.py",
    "tests/python/test_email_provider.py",
    "tests/python/test_sms_provider.py",
    "tests/python/test_rcs_provider.py",
    "tests/python/test_messenger_provider.py",
    "tests/python/test_telegram_provider.py",
}
# The one shared file a provider adds a line to: the list of the vendors.
VENDOR_LIST = "bindings/python/src/vendors/mod.rs"

# What a vendor's module of the package does not define: each is written
# once, for every provider.
WRITTEN_ONCE = {
    "__init__",
    "__new__",
    "__init_subclass__",
    "__pydantic_init_subclass__",
    "__repr__",
    "__repr_args__",
    "__str__",
    "model_post_init",
}
# How a class's name is read: no shared module reads one.
NAMES_OF_A_CLASS = {"__name__", "__qualname__", "__module__", "__class__"}
# The one read of a class's name in the shared part, and why it tells no
# provider from another: RoomKit's exception_text, copied with its code
# (test_buzz_source.py holds the copy to RoomKit's), writes a failure that
# says nothing as its exception's class, never a provider's.
READ_BY_ROOMKIT_S_COPY = "python/roomkit_providers/buzz/_url_refusal.py: __name__"

# The two classes a vendor's own derive from, each by the shared module that
# defines it, and the keywords each takes in a class statement.
SPECIALIZED_PROVIDERS = {
    "WorkerProvider": "stt",
    "TimelineProvider": "tts",
    "EmbeddedProvider": "stt",
    "PackProvider": "stt",
    "PhraseProvider": "stt",
    "StreamingProvider": "stt",
    "RecordingProvider": "stt",
    "LocalStreamingProvider": "stt",
    "SymmetricPCMProvider": "realtime",
    "InteractiveProvider": "realtime",
    "DirectProvider": "realtime",
    "HttpProvider": "llm",
    "HttpImageProvider": "image",
    "RemoteVision": "vision",
    "RegionalProvider": "llm",
}
SHARED_CLASSES = {
    "Config": "_config",
    "LocalConfig": "_config",
    "Provider": "_provider",
    **dict.fromkeys(SPECIALIZED_PROVIDERS, "_provider"),
    "LocalModel": "_provider",
    "ManagedModel": "_provider",
    "ManagedServer": "_provider",
    "ModelLibrary": "_provider",
    "Endpoint": "_provider",
    "Multimodal": "_provider",
    "Api": "_provider",
    "Gateway": "_provider",
    "Source": "_provider",
}
# The shared classes a vendor's source derives from: a source beside its
# provider, which its provider is built over.
SOURCES = {"Gateway", "Source"}
OF_A_CONFIGURATION = {"vendor", "stands_for", "decided", "rewritten", "urls", "key"}
OF_A_PROVIDER = {"config"}
# What a provider's class statement states beside, by its kind: the
# arguments an SMS or an RCS provider's constructor and signature check
# take of their own, whether an SMS provider joins a split MMS, and the
# members of a request's metadata a language model's provider reads, with the
# one that carries the room's id. A kind not listed states nothing beside.
OWN_OF_A_KIND = {
    "sms": {"keys", "verify", "mms"},
    "rcs": {"keys", "verify"},
    "llm": {"metadata", "room_as"},
}
OF_A_KIND_S_PROVIDER = set().union(*OWN_OF_A_KIND.values())
# The shared makers of a vendor's webhook readers, each by the shared
# module that defines it: a vendor's module of a kind listed in
# READERS_OF_A_KIND assigns what each of its kind's makes.
SHARED_READERS = {
    "webhook_reader": "_provider",
    "webhook_meta_reader": "_provider",
    "message_reader": "_provider",
    "update_reader": "_provider",
    "callback_reader": "_provider",
    "entity_reader": "_provider",
    "mention_reader": "_provider",
    "activity_reader": "_provider",
    "bot_added_reader": "_provider",
    "reactions_reader": "_provider",
    "parser_reader": "_provider",
    "event_reader": "_provider",
    "reaction_reader": "_provider",
}
READERS_OF_A_KIND = {
    "sms": set(SHARED_READERS),
    "rcs": {"webhook_reader"},
    "messenger": {"webhook_reader"},
    "telegram": {
        "webhook_reader",
        "message_reader",
        "update_reader",
        "callback_reader",
        "entity_reader",
        "mention_reader",
    },
    "teams": {"webhook_reader", "activity_reader", "bot_added_reader", "reactions_reader"},
    "http": {"webhook_reader"},
    "discord": {"message_reader", "parser_reader"},
    "buzz": {"event_reader", "parser_reader", "reaction_reader"},
}
# Where else a vendor's module of the package imports names from: for its
# members' types, and RoomKit's configuration of the same provider, a name
# that ends as one. A member RoomKit types as a callable is typed with the
# same names, which `collections.abc` holds, and left out of the JSON
# schema as RoomKit leaves it out (`pydantic.json_schema`).
FOR_THE_MEMBERS = {"__future__", "typing", "collections.abc", "pydantic", "pydantic.json_schema"}
ROOMKIT = "roomkit"
A_CONFIGURATION = "Config"
# How Rust reads the environment, at run time or as it compiles.
ENVIRONMENT = re.compile(r"\b(?:option_)?env\b")


def kinds() -> list[Path]:
    """The package's directories of providers, one per kind."""
    return sorted(path for path in PACKAGE.iterdir() if (path / "__init__.py").is_file())


# The kind of provider whose vendors the binding names by the vendor alone:
# a vendor of another kind is ``<vendor>_<kind>`` there.
LANGUAGE_MODELS = "llm"


# Standalone clients, including voice management, do not use the provider
# factory. Keep their inventory separate from the shared code it checks.
STANDALONE_CLIENTS = {
    PACKAGE / module: BINDING / binding
    for module, binding in json.loads((TESTS / "standalone_clients.json").read_text()).items()
}


# Adapters reuse a native provider, a caller-owned SDK client or a local
# Python engine. The inventory names each explicitly, like the API snapshot.
ADAPTERS = {
    PACKAGE / path for path in json.loads((TESTS / "adapter_modules.json").read_text("utf-8"))
}


# Original clients remain private while applications migrate their imports.
# Their SDK-specific transports are isolated from the native provider modules.
LEGACY_REALTIME = {
    PACKAGE / path: dependency
    for path, dependency in json.loads(
        (TESTS / "legacy_realtime_modules.json").read_text("utf-8")
    ).items()
}


# Local DSP adapters can locate native libraries and read an SDK license.
# They have no HTTP transport and are separate from the client adapters.
PIPELINE = {
    PACKAGE / "pipeline" / path: key
    for path, key in json.loads((TESTS / "pipeline_modules.json").read_text("utf-8")).items()
}


def package_modules() -> dict[str, Path]:
    """The vendors' modules of the package, by vendor as the binding names
    it: the public modules of each kind."""
    modules = (module for kind in kinds() for module in kind.glob("*.py"))
    return {
        module.stem
        if module.parent.name == LANGUAGE_MODELS
        else f"{module.stem}_{module.parent.name}": module
        for module in modules
        if not module.name.startswith("_")
        and module not in STANDALONE_CLIENTS
        and module not in ADAPTERS
        and module != PACKAGE / "pipeline/agc.py"
    }


def binding_modules() -> dict[str, Path]:
    """The vendors' modules of the binding, by vendor: those beside their
    list."""
    modules = (BINDING / "vendors").glob("*.rs")
    return {module.stem: module for module in modules if module.stem != "mod"}


# The vendors' modules named by a word of RoomKit's contract, which the
# shared part holds as the contract's word: such a vendor is searched by the
# binding's name of it alone, ``<vendor>_<kind>``.
WORDS_OF_THE_CONTRACT = {"webhook", "bot", "relay"}


def names_of(package: dict[str, Path], binding: dict[str, Path]) -> set[str]:
    """Every vendor's name as the shared part must not hold it: as the
    binding names it, and as its module of the package does, unless that is
    a word of the contract."""
    stems = {module.stem for module in package.values()} - WORDS_OF_THE_CONTRACT
    return set(package) | set(binding) | stems


def vendors() -> set[str]:
    return names_of(package_modules(), binding_modules())


def found_shared() -> set[str]:
    """Every file of the package and of the binding that is no vendor's."""
    own = {*package_modules().values(), *binding_modules().values(), ROOT / VENDOR_LIST}
    own.update(ADAPTERS)
    own.update(LEGACY_REALTIME)
    own.update(PIPELINE)
    own.update(STANDALONE_CLIENTS)
    own.update(STANDALONE_CLIENTS.values())
    package = [*PACKAGE.rglob("*.py"), *PACKAGE.rglob("*.pyi")]
    found = [path for path in [*package, *BINDING.rglob("*.rs")] if path not in own]
    return {str(path.relative_to(ROOT)) for path in found}


def letters(text: str) -> str:
    """`text` as its letters and digits alone, in lower case: a name written
    in two pieces, or in another case, reads as the name."""
    return "".join(character for character in text.lower() if character.isalnum())


# The words of RoomKit's contract and of Python that hold a vendor's name:
# read as the words they are, never as the name.
WORDS_HOLDING_A_NAME = ("metadata", "metaclass", "webhookmeta", "extractsmsmeta")


def unnamed(text: str) -> str:
    """`text` as `letters` reads it, without the words that hold a vendor's
    name."""
    read = letters(text)
    for word in WORDS_HOLDING_A_NAME:
        read = read.replace(word, " ")
    return read


def named_in(files: list[Path], names: set[str]) -> list[str]:
    """Each of `names` each of `files` holds, as ``file: name``."""
    return [
        f"{path.name}: {name}"
        for path in files
        for name in sorted(names)
        if letters(name) in unnamed(path.read_text(encoding="utf-8"))
    ]


def imports(path: Path) -> set[str]:
    """The modules `path` imports, a name imported from one included."""
    found = set()
    for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
        if isinstance(node, ast.Import):
            found |= {alias.name for alias in node.names}
        elif isinstance(node, ast.ImportFrom):
            module = "." * node.level + (node.module or "")
            found |= {module, *(f"{module}.{alias.name}" for alias in node.names)}
    return found


def _sdk_type_import(node: ast.stmt) -> bool:
    """Type check both configs. At runtime only alias the local class."""
    match node:
        case ast.If(
            test=ast.Name(id="TYPE_CHECKING"),
            body=[
                ast.ImportFrom(
                    level=0, module=str(module), names=[ast.alias(name=name, asname=alias)]
                ),
                ast.Assign(
                    targets=[ast.Name(id="_Accepted")],
                    value=ast.BinOp(left=ast.Name(id=own), op=ast.BitOr(), right=ast.Name(id=sdk)),
                ),
            ],
            orelse=[ast.Assign(targets=[ast.Name(id="_Accepted")], value=ast.Name(id=local))],
        ):
            return (
                module.startswith("roomkit.")
                and name.endswith("Config")
                and sdk == alias == "RoomKit" + name
                and own == local
            )
        case _:
            return False


def _is_docstring(node: ast.AST) -> bool:
    value = getattr(node, "value", None)
    return isinstance(node, ast.Expr) and isinstance(getattr(value, "value", None), str)


def _assigns(node: ast.AST, name: str) -> bool:
    """Whether `node` assigns to the one name `name`, a list of texts."""
    if not (isinstance(node, ast.Assign) and isinstance(node.value, ast.List)):
        return False
    targets = [target.id for target in node.targets if isinstance(target, ast.Name)]
    return targets == [name] and all(isinstance(item, ast.Constant) for item in node.value.elts)


def _is_a_member_s_rule(node: ast.AST) -> bool:
    """Whether `node` is the rule of a configuration's member, or of its
    members together: a function of a private name that pydantic's
    `field_validator` decorates, or its `model_validator`, as RoomKit's
    configuration states a rule across members."""
    if not isinstance(node, ast.FunctionDef) or not node.name.startswith("_"):
        return False
    if node.name.startswith("__"):
        return False
    decorators = [
        getattr(getattr(decorator, "func", decorator), "id", None)
        for decorator in node.decorator_list
    ]
    return sorted(decorators) in (["classmethod", "field_validator"], ["model_validator"])


def _is_preset(node: ast.AST) -> bool:
    """A named constructor only selects keyword values for the same configuration."""
    if not isinstance(node, ast.FunctionDef) or node.name.startswith("_"):
        return False
    if [ast.unparse(d) for d in node.decorator_list] != ["classmethod"]:
        return False
    if not node.args.args or node.args.args[0].arg != "cls":
        return False
    body = [part for part in node.body if not _is_docstring(part)]
    if len(body) != 1 or not isinstance(body[0], ast.Return):
        return False
    call = body[0].value
    if not isinstance(call, ast.Call) or ast.unparse(call.func) != "cls" or call.args:
        return False
    return all(kw.arg is not None for kw in call.keywords) and all(
        ast.unparse(child.func) in {"SecretStr", "isinstance"}
        for kw in call.keywords
        for child in ast.walk(kw.value)
        if isinstance(child, ast.Call)
    )


# Speech configuration deals with binary reference clips, speaker labels
# and the public URL of the negotiated stream. No transport imports.
SPEECH_DATA = {
    "base64": {"b64encode"},
    "roomkit.voice": {"speaker_label", "AudioChunk"},
    "dataclasses": {"dataclass"},
    "re": {"match"},
    "pathlib": {"Path"},
    "urllib.parse": {"parse_qsl", "urlencode", "urlsplit", "urlunsplit"},
}


def imported_beyond_the_list(
    tree: ast.AST, *, classifiers: bool = False, speech: bool = False
) -> list[str]:
    """What `tree`, a vendor's module, imports that it may not, wherever
    the import is written. A module imported whole is a handle on all it
    holds, so every import is of names, from the short list."""
    beyond = []
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            beyond += [f"import {alias.name}" for alias in node.names]
        if not isinstance(node, ast.ImportFrom):
            continue
        module = node.module or ""
        for alias in node.names:
            if node.level:
                shared = SHARED_CLASSES.get(alias.name) or SHARED_READERS.get(alias.name)
                allowed = node.level == 1 and shared == module
            elif speech and alias.name in SPEECH_DATA.get(module, ()):
                allowed = alias.asname is None
            elif module.split(".")[0] == ROOMKIT:
                allowed = alias.name.endswith(A_CONFIGURATION) or (
                    classifiers
                    and module == "roomkit.classifiers"
                    and alias.name.endswith("Classifier")
                    and alias.asname == f"RoomKit{alias.name}"
                )
            else:
                allowed = module in FOR_THE_MEMBERS and alias.name != "*"
            if not allowed:
                beyond.append(f"from {'.' * node.level}{module} import {alias.name}")
    return beyond


def _catalogue(node: ast.stmt) -> bool:
    """Permit only immutable data at module level, never arbitrary calls."""
    if isinstance(node, ast.Assign) and len(node.targets) == 1:
        target = node.targets[0]
    elif isinstance(node, ast.AnnAssign):
        target = node.target
    else:
        return False
    if not isinstance(target, ast.Name) or not target.id.isupper():
        return False
    value = node.value
    if isinstance(value, ast.Call) and ast.unparse(value.func) == "frozenset":
        return (
            len(value.args) == 1
            and not value.keywords
            and isinstance(value.args[0], ast.Set)
            and all(isinstance(item, ast.Constant) for item in value.args[0].elts)
        )
    return value is not None and _is_literal(value)


def _timeline_event(node: ast.ClassDef, classes: list[ast.ClassDef]) -> bool:
    """Only a frozen, data-only class passed as the timeline's event type."""
    return (
        not node.bases
        and not node.keywords
        and [ast.unparse(d) for d in node.decorator_list] == ["dataclass(frozen=True, slots=True)"]
        and all(
            _is_docstring(part)
            or (
                isinstance(part, ast.AnnAssign)
                and (part.value is None or isinstance(part.value, ast.Constant))
            )
            for part in node.body
        )
        and any(
            kw.arg == "event" and ast.unparse(kw.value) == node.name
            for provider in classes
            if kind_of(provider) == "provider"
            for kw in provider.keywords
        )
    )


def _conversion_call(call: ast.Call) -> bool:
    func = call.func
    if isinstance(func, ast.Name):
        return func.id == "min" or func.id in SPEECH_DATA["urllib.parse"]
    return isinstance(func, ast.Attribute) and (
        (isinstance(func.value, ast.Dict) and func.attr == "get")
        or (isinstance(func.value, ast.Attribute) and func.attr == "rstrip")
    )


def _config_view(node: ast.AST, fields: set[str]) -> bool:
    """Read-only URL properties and projections of declared, non-private fields only."""
    if not isinstance(node, ast.FunctionDef) or ast.unparse(node.args) != "self":
        return False
    if node.name in {"base_url", "api_url"}:
        if not _speech_setting(node) or ast.unparse(node.decorator_list[0]) != "property":
            return False
    elif node.name in {"sampling_body", "chat_template_kwargs"}:
        if node.decorator_list or not isinstance(node.body[-1], ast.Return):
            return False
        if not isinstance(node.body[-1].value, ast.DictComp):
            return False
    else:
        return False
    for item in ast.walk(node):
        if isinstance(
            item, (ast.Call, ast.Delete, ast.Raise, ast.Import, ast.ImportFrom, ast.AugAssign)
        ):
            return False
        if isinstance(item, ast.Attribute) and not (
            isinstance(item.ctx, ast.Load)
            and isinstance(item.value, ast.Name)
            and item.value.id == "self"
            and item.attr in fields
        ):
            return False
    return True


def _speech_setting(node: ast.AST) -> bool:
    """Only derived values and private JSON serializers of declared fields."""
    if not isinstance(node, ast.FunctionDef) or len(node.decorator_list) != 1:
        return False
    decorator = node.decorator_list[0]
    if isinstance(decorator, ast.Name) and decorator.id == "property":
        return (
            not node.name.startswith("_")
            and ast.unparse(node.args) == "self"
            and all(_conversion_call(item) for item in ast.walk(node) if isinstance(item, ast.Call))
            and not any(
                isinstance(item, (ast.Attribute, ast.Subscript))
                and isinstance(item.ctx, (ast.Store, ast.Del))
                for item in ast.walk(node)
            )
        )
    return (
        node.name.startswith("_")
        and not node.name.startswith("__")
        and isinstance(decorator, ast.Call)
        and ast.unparse(decorator.func) == "field_serializer"
        and len(decorator.args) == 1
        and isinstance(decorator.args[0], ast.Constant)
        and len(decorator.keywords) == 1
        and ast.unparse(decorator.keywords[0]) == "when_used='json'"
    )


def _frozen_setting(node: ast.ClassDef, fields: set[str]) -> bool:
    """A nested value must be referenced by a configuration field."""
    return (
        node.name in fields
        and not node.decorator_list
        and len(node.bases) == 1
        and ast.unparse(node.bases[0]) == "BaseModel"
        and {ast.unparse(kw) for kw in node.keywords} == {"extra='forbid'", "frozen=True"}
    )


def kind_of(node: ast.ClassDef) -> str | None:
    """What `node`, a class statement of a vendor's module, is by its bases
    and its keywords: a configuration, which derives from the shared one
    alone; a provider, which derives from the shared one alone, over its
    configurations; or neither. A first base from elsewhere would make the
    shared class's methods another's."""
    keywords = {keyword.arg for keyword in node.keywords}
    bases = node.bases
    # A provider may add a shared constructor, lifecycle or content mixin.
    managed = (
        len(bases) == 2
        and isinstance(bases[0], ast.Name)
        and bases[0].id in {"ManagedServer", "ModelLibrary", "Endpoint", "LocalModel", "Multimodal"}
    )
    if managed:
        bases = bases[1:]
    if len(bases) != 1:
        return None
    (base,) = bases
    if not managed and isinstance(base, ast.Name) and base.id in {"Config", "LocalConfig"}:
        # A strict configuration can reject misspelled options. Never allow
        # a class to accept arbitrary extras or compute the policy at runtime.
        if any(
            kw.arg == "extra" and kw.value.value == "forbid"
            for kw in node.keywords
            if isinstance(kw.value, ast.Constant)
        ):
            keywords.discard("extra")
        stated = "vendor" in keywords and keywords <= OF_A_CONFIGURATION
        return "configuration" if stated else None
    # A Telegram vendor's class of its API alone, beside its provider.
    if not managed and isinstance(base, ast.Name) and base.id == "Api":
        return "provider" if keywords == OF_A_PROVIDER else None
    over = base.value if isinstance(base, ast.Subscript) else None
    # A Discord vendor's gateway, or a Buzz vendor's relay: a source beside
    # its provider.
    if not managed and isinstance(over, ast.Name) and over.id in SOURCES:
        return "provider" if keywords == OF_A_PROVIDER else None
    if not managed and isinstance(over, ast.Name) and over.id in SPECIALIZED_PROVIDERS:
        if over.id == "TimelineProvider":
            event = next((kw.value for kw in node.keywords if kw.arg == "event"), None)
            if not isinstance(event, ast.Name):
                return None
            keywords.discard("event")
        return "provider" if keywords == OF_A_PROVIDER else None
    if isinstance(over, ast.Name) and over.id == "Provider":
        stated = OF_A_PROVIDER <= keywords <= OF_A_PROVIDER | OF_A_KIND_S_PROVIDER
        literal = all(
            _is_literal(keyword.value)
            for keyword in node.keywords
            if keyword.arg in OF_A_KIND_S_PROVIDER
        )
        return "provider" if stated and literal else None
    return None


def source_of(node: ast.ClassDef) -> str | None:
    """The shared source `node` derives from, if any: a Discord vendor's
    gateway, a Buzz vendor's relay, which its provider is built over."""
    for base in node.bases:
        over = base.value if isinstance(base, ast.Subscript) else None
        if isinstance(over, ast.Name) and over.id in SOURCES:
            return over.id
    return None


def beside_its_provider(node: ast.ClassDef) -> bool:
    """Whether `node` derives from a shared source: a vendor's source,
    which its provider is built over."""
    return source_of(node) is not None


def _is_literal(node: ast.AST) -> bool:
    """Whether `node` is a literal: a constant, or a tuple of constants."""
    if isinstance(node, ast.Tuple):
        return all(isinstance(item, ast.Constant) for item in node.elts)
    return isinstance(node, ast.Constant)


def reads_a_webhook(
    node: ast.AST, vendor: str | None, makers: set[str] | frozenset[str] = frozenset(SHARED_READERS)
) -> bool:
    """Whether `node` assigns one name what a shared maker of a webhook's
    readers, one of `makers`, makes of literal texts, the first `vendor`:
    the one statement an SMS or an RCS vendor's module holds beside its
    imports and its classes."""
    if not (isinstance(node, ast.Assign) and len(node.targets) == 1):
        return False
    call = node.value
    if not (isinstance(node.targets[0], ast.Name) and isinstance(call, ast.Call)):
        return False
    maker = getattr(call.func, "id", None)
    texts = [getattr(argument, "value", None) for argument in call.args]
    return (
        maker in makers
        and not call.keywords
        and all(isinstance(argument, ast.Constant) for argument in call.args)
        and all(isinstance(text, str) for text in texts)
        and texts[:1] == [vendor]
    )


def vendor_of(tree: ast.Module) -> str | None:
    """The name a vendor's module states its configuration's vendor by."""
    for node in tree.body:
        if isinstance(node, ast.ClassDef):
            for keyword in node.keywords:
                if keyword.arg == "vendor" and isinstance(keyword.value, ast.Constant):
                    return keyword.value.value
    return None


def defined_in(node: ast.ClassDef) -> set[str]:
    """The names the body of `node` defines: its methods, and what it
    assigns or annotates."""
    names = set()
    for part in node.body:
        if isinstance(part, ast.FunctionDef | ast.AsyncFunctionDef | ast.ClassDef):
            names.add(part.name)
        elif isinstance(part, ast.AnnAssign | ast.Assign):
            targets = [part.target] if isinstance(part, ast.AnnAssign) else part.targets
            names |= {target.id for target in targets if isinstance(target, ast.Name)}
    return names


def shared_classes(kind: Path, module: str, name: str) -> list[ast.ClassDef]:
    """The class `name` the shared module `module` of `kind` defines, with
    each it derives from that the module takes from another kind's, or the
    class it takes under that name: what a vendor's class derives from.
    Empty where the module holds no such class."""
    tree = ast.parse((kind / f"{module}.py").read_text(encoding="utf-8"))
    # Each name the module takes from another kind's, as it holds it.
    taken = {
        alias.asname or alias.name: (node.module, alias.name)
        for node in tree.body
        if isinstance(node, ast.ImportFrom) and node.level == 2 and node.module
        for alias in node.names
    }

    def held(local: str) -> list[ast.ClassDef]:
        other, _, taken_from = taken[local][0].partition(".")
        return shared_classes(PACKAGE / other, taken_from, taken[local][1])

    for node in tree.body:
        if isinstance(node, ast.ClassDef) and node.name == name:
            bases = [base.id for base in node.bases if isinstance(base, ast.Name)]
            return [node, *(found for base in bases if base in taken for found in held(base))]
    return held(name) if name in taken else []


def defined_by_the_shared_classes(kind: Path) -> dict[str, set[str]]:
    """What each shared class of `kind` defines, by the class's name: the
    classes its shared modules hold, with what they derive from."""
    defined = {}
    for name, module in SHARED_CLASSES.items():
        shared = shared_classes(kind, module, name)
        if shared:
            defined[name] = set().union(*(defined_in(node) for node in shared))
    return defined


def taken_from_the_shared_class(tree: ast.Module, defined: dict[str, set[str]]) -> list[str]:
    """The names a class of `tree`, a vendor's module, defines that the
    shared class it derives from defines too: each would replace what is
    written once."""
    taken = []
    for node in tree.body:
        if not isinstance(node, ast.ClassDef):
            continue
        for base in node.bases:
            over = base.value if isinstance(base, ast.Subscript) else base
            shared = defined.get(getattr(over, "id", ""), set())
            if isinstance(over, ast.Name) and over.id in SPECIALIZED_PROVIDERS:
                shared = shared | defined["Provider"]
                if over.id == "LocalStreamingProvider":
                    shared = shared | defined["StreamingProvider"]
            if isinstance(over, ast.Name) and over.id == "LocalConfig":
                shared = shared | defined["Config"]
            taken += [f"{node.name}.{name}" for name in sorted(defined_in(node) & shared)]
    return taken


def reading_the_environment(text: str) -> list[str]:
    """The lines of `text`, a Rust module, that read the environment."""
    return [line.strip() for line in text.splitlines() if ENVIRONMENT.search(line)]


class GenericTests(unittest.TestCase):
    def test_the_package_and_the_binding_hold_the_same_vendors(self) -> None:
        self.assertEqual(set(package_modules()), set(binding_modules()))
        self.assertGreaterEqual(len(vendors()), 1)
        # A vendor's module's own name is searched, as the binding's name of
        # it is: an image vendor that is no language model's is found by its
        # module's name too.
        alone = {"acme_image": PACKAGE / "image/acme.py"}
        self.assertIn("acme", names_of(alone, {"acme_image": BINDING / "vendors/acme_image.rs"}))

    def test_local_audio_adapters_only_read_their_documented_environment(self) -> None:
        reads = set()
        for path in PIPELINE:
            tree = ast.parse(path.read_text("utf-8"))
            for node in ast.walk(tree):
                if isinstance(node, (ast.Import, ast.ImportFrom)):
                    modules = [item.name for item in node.names]
                    if isinstance(node, ast.ImportFrom):
                        modules.append(node.module or "")
                    for name in modules:
                        self.assertNotIn(name.split(".")[0], {"httpx2", "httpx", "_native"})
                if isinstance(node, ast.Call) and ast.unparse(node.func) == "os.environ.get":
                    reads.add((path, ast.literal_eval(node.args[0])))
        self.assertEqual(reads, {(path, key) for path, key in PIPELINE.items() if key})

    def test_legacy_clients_are_isolated_from_native_providers(self) -> None:
        root = PACKAGE / "realtime" / "_compat"
        self.assertEqual(set(LEGACY_REALTIME), set(root.rglob("*.py")))
        for path in PACKAGE.rglob("*.py"):
            if path not in LEGACY_REALTIME:
                self.assertFalse(any("_compat" in name.split(".") for name in imports(path)), path)
                continue
            for name in imports(path):
                self.assertNotIn("_native", name.split("."))
                if name.split(".")[0] in {"os", "httpx", "httpx2"}:
                    self.assertEqual(LEGACY_REALTIME[path], name.split(".")[0])

    def test_adapters_neither_create_transports_nor_read_environment(self) -> None:
        for path in ADAPTERS:
            with self.subTest(path=path.name):
                tree = ast.parse(path.read_text(encoding="utf-8"))
                for node in ast.walk(tree):
                    if isinstance(node, (ast.Import, ast.ImportFrom)):
                        modules = [item.name for item in node.names]
                        if isinstance(node, ast.ImportFrom):
                            modules.append(node.module or "")
                        for name in modules:
                            self.assertNotIn(
                                name.split(".")[0], {"os", "httpx2", "httpx", "_native"}
                            )
                    if isinstance(node, ast.ClassDef):
                        self.assertFalse(node.keywords)

    def test_standalone_clients_are_not_vendor_factories(self) -> None:
        for module, binding in STANDALONE_CLIENTS.items():
            with self.subTest(module=module.name):
                tree = ast.parse(module.read_text(encoding="utf-8"))
                classes = [node for node in tree.body if isinstance(node, ast.ClassDef)]
                self.assertTrue(classes)
                if binding.name == "voice_library.rs":
                    self.assertEqual(
                        [[ast.unparse(base) for base in node.bases] for node in classes],
                        [["Config"], ["Library"]],
                    )
                    self.assertEqual(kind_of(classes[0]), "configuration")
                    self.assertFalse(classes[1].keywords)
                elif binding.name == "wake.rs":
                    # The detector is one of RoomKit's, and its settings no provider's.
                    self.assertEqual(
                        [[ast.unparse(base) for base in node.bases] for node in classes],
                        [[], ["WakeWordDetector"]],
                    )
                else:
                    for node in classes:
                        self.assertFalse(node.bases or node.keywords)
                native = binding.read_text(encoding="utf-8")
                self.assertNotIn("Vendor for", native)
                self.assertEqual(reading_the_environment(native), [])
                self.assertIn("fork::ensure_unforked()?", native)

    def test_what_is_shared_is_every_file_that_is_no_vendor_s(self) -> None:
        self.assertEqual(found_shared(), SHARED_MODULES)
        for test in SHARED_TESTS:
            self.assertTrue((ROOT / test).is_file(), test)

    def test_a_test_of_the_shared_part_is_held_to_the_criterion(self) -> None:
        """A test that imports what every provider shares, and no vendor's
        module, is a test of the shared part."""
        shared = {
            f"roomkit_providers.{kind.name}.{module}"
            for kind in kinds()
            for module in ("_provider", "_config")
        }
        own = {
            f"roomkit_providers.{module.parent.name}.{module.stem}"
            for module in package_modules().values()
        }
        of_the_shared_part = {
            f"tests/python/{test.name}"
            for test in TESTS.glob("*.py")
            if imports(test) & shared and not imports(test) & own
        }
        self.assertEqual(of_the_shared_part | {"tests/python/test_generic.py"}, SHARED_TESTS)

    def test_what_every_provider_shares_holds_no_vendor_s_name(self) -> None:
        files = [ROOT / name for name in sorted(SHARED_MODULES | SHARED_TESTS)]
        self.assertEqual(named_in(files, vendors()), [], "a provider's own part is its module's")

    def test_the_search_finds_a_vendor_s_name_however_it_is_written(self) -> None:
        """The search bites: on each vendor's own modules, on the list of
        the vendors, and on a name written in pieces or in another case."""
        for vendor, module in sorted(package_modules().items()):
            own = [module, binding_modules()[vendor], ROOT / VENDOR_LIST]
            # By its module's name: a vendor of another kind may write the
            # binding's name of it, ``<vendor>_<kind>``, in the list alone.
            self.assertEqual(len(named_in(own, {module.stem})), 3, vendor)
        # Each name a vendor goes by, its module's own among them: an image
        # vendor named in the shared part as its module is named is found.
        for vendor in sorted(vendors()):
            half = len(vendor) // 2
            written = [
                f'if label == "{vendor}":',
                f'if label == "{vendor[:half]}" + "{vendor[half:]}":',
                f'concat!("{vendor[:half]}", "{vendor[half:]}")',
                f"class {vendor.upper()}Config:",
                f"type(self).__name__ == {vendor.title()!r}",
            ]
            for line in written:
                with tempfile.TemporaryDirectory() as directory:
                    sample = Path(directory) / "sample.py"
                    sample.write_text(f"{line}\n", encoding="utf-8")
                    # A vendor's name may hold another vendor's name:
                    # the vendor's own is found.
                    self.assertIn(f"sample.py: {vendor}", named_in([sample], vendors()), line)
        with tempfile.TemporaryDirectory() as directory:
            sample = Path(directory) / "sample.py"
            sample.write_text("if label == self.label:\n", encoding="utf-8")
            self.assertEqual(named_in([sample], vendors()), [])
        # A word of the contract that holds a vendor's name is no name; the
        # name beside it still is.
        held = {
            vendor
            for vendor in vendors()
            if any(letters(vendor) in word for word in WORDS_HOLDING_A_NAME)
        }
        for vendor in sorted(held):
            with tempfile.TemporaryDirectory() as directory:
                sample = Path(directory) / "sample.py"
                sample.write_text("context.metadata[API_KEY_METADATA_KEY]\n", encoding="utf-8")
                self.assertEqual(named_in([sample], {vendor}), [], vendor)
                sample.write_text(f'context.metadata["{vendor}"]\n', encoding="utf-8")
                self.assertEqual(named_in([sample], {vendor}), [f"sample.py: {vendor}"])

    def test_nothing_shared_reads_the_name_of_a_class(self) -> None:
        """A provider is told from another by nothing: no shared module of
        the package reads a class's name, but for RoomKit's copied words of
        a failure, and none of the binding a type's."""
        read = []
        for name in sorted(SHARED_MODULES):
            path = ROOT / name
            if path.suffix == ".rs":
                read += [f"{name}: type_name"] * ("type_name" in path.read_text(encoding="utf-8"))
                continue
            tree = ast.parse(path.read_text(encoding="utf-8"))
            read += [
                f"{name}: {node.attr}"
                for node in ast.walk(tree)
                if isinstance(node, ast.Attribute) and node.attr in NAMES_OF_A_CLASS
            ]
        self.assertEqual(read, [READ_BY_ROOMKIT_S_COPY])

    def test_a_vendor_s_module_is_imports_and_class_statements(self) -> None:
        """Nothing runs when a vendor's module is imported but its imports
        and its class statements: it changes nothing of the shared part.
        Of that part it imports the two classes its own derive from, and
        beyond it names from a short list: no module whole, which would be
        a handle on the shared part, and nothing that reads the process."""
        for vendor, module in sorted(package_modules().items()):
            with self.subTest(vendor=vendor):
                tree = ast.parse(module.read_text(encoding="utf-8"))
                makers = READERS_OF_A_KIND.get(module.parent.name, set())
                others = [
                    type(node).__name__
                    for node in tree.body
                    if not (
                        isinstance(node, ast.Import | ast.ImportFrom | ast.ClassDef)
                        or _is_docstring(node)
                        or _sdk_type_import(node)
                        or _assigns(node, "__all__")
                        or (module.parent.name == "tts" and _catalogue(node))
                        or (makers and reads_a_webhook(node, vendor_of(tree), makers))
                    )
                ]
                self.assertEqual(others, [])
                shared = {
                    f"{node.module}.{alias.name}"
                    for node in tree.body
                    if isinstance(node, ast.ImportFrom) and node.level
                    for alias in node.names
                }
                specialized = {
                    base.value.id
                    for node in tree.body
                    if isinstance(node, ast.ClassDef)
                    for base in node.bases
                    if isinstance(base, ast.Subscript)
                    and isinstance(base.value, ast.Name)
                    and base.value.id in SPECIALIZED_PROVIDERS
                }
                if specialized:
                    self.assertEqual(len(specialized), 1)
                    self.assertEqual(
                        module.parent.name, SPECIALIZED_PROVIDERS[next(iter(specialized))]
                    )
                provider = next(iter(specialized), "Provider")
                local = provider == "LocalStreamingProvider" or (
                    module.parent.name == "tts" and "_config.LocalConfig" in shared
                )
                config = "LocalConfig" if local else "Config"
                expected = {f"_config.{config}", f"_provider.{provider}"}
                mixins = ("ManagedServer", "ModelLibrary")
                if module.parent.name == "classifiers":
                    mixins += ("Endpoint", "LocalModel", "Multimodal")
                for mixin in mixins:
                    if any(
                        isinstance(node, ast.ClassDef)
                        and any(
                            isinstance(base, ast.Name) and base.id == mixin for base in node.bases
                        )
                        for node in tree.body
                    ):
                        expected.add(f"_provider.{mixin}")
                if "_provider.ModelLibrary" in expected:
                    expected.add("_provider.ManagedModel")
                if any(
                    isinstance(node, ast.ClassDef)
                    and any(isinstance(base, ast.Name) and base.id == "Api" for base in node.bases)
                    for node in tree.body
                ):
                    expected.add("_provider.Api")
                expected |= {
                    f"_provider.{source_of(node)}"
                    for node in tree.body
                    if isinstance(node, ast.ClassDef) and beside_its_provider(node)
                }
                readers = {f"{SHARED_READERS[name]}.{name}" for name in makers}
                self.assertEqual(shared - readers, expected)
                self.assertEqual(
                    imported_beyond_the_list(
                        tree,
                        classifiers=module.parent.name == "classifiers",
                        speech=module.parent.name in {"stt", "tts"},
                    ),
                    [],
                )

    def test_a_vendor_s_classes_hold_a_class_statement_s_worth(self) -> None:
        """A vendor's provider is a class statement and a docstring: it
        defines no method, so it overrides none. Its configuration states
        its members, their validation rules, read-only views and named presets."""
        for vendor, module in sorted(package_modules().items()):
            tree = ast.parse(module.read_text(encoding="utf-8"))
            classes = [node for node in tree.body if isinstance(node, ast.ClassDef)]
            speech = module.parent.name == "stt"
            fields = {
                name.id
                for config in classes
                if kind_of(config) == "configuration"
                for field in config.body
                if isinstance(field, ast.AnnAssign)
                for name in ast.walk(field.annotation)
                if isinstance(name, ast.Name)
            }
            kinds_held = sorted(
                str(kind_of(node))
                for node in classes
                if not (module.parent.name in {"stt", "realtime"} and _frozen_setting(node, fields))
                and not (module.parent.name == "tts" and _timeline_event(node, classes))
            )
            # A Telegram vendor states its API alone beside its provider, a
            # Discord vendor its gateway, a Buzz vendor its relay.
            api = any(
                (isinstance(base, ast.Name) and base.id == "Api") or beside_its_provider(node)
                for node in classes
                for base in node.bases
            )
            expected = ["configuration", "provider", "provider"] if api else None
            self.assertEqual(kinds_held, expected or ["configuration", "provider"], vendor)
            # What a provider of a kind states of its own, no other states.
            stated = {
                keyword.arg
                for node in classes
                if kind_of(node) == "provider"
                for keyword in node.keywords
            }
            own = OWN_OF_A_KIND.get(module.parent.name, set())
            if module.parent.name == "tts" and "event" in stated:
                self.assertTrue(any(_timeline_event(node, classes) for node in classes))
                own = {"event"}
            self.assertLessEqual(stated - OF_A_PROVIDER, own, vendor)
            for node in classes:
                with self.subTest(vendor=vendor, name=node.name):
                    body = [part for part in node.body if not _is_docstring(part)]
                    if kind_of(node) == "provider":
                        self.assertEqual([type(part).__name__ for part in body], [])
                    else:
                        members = {
                            part.target.id
                            for part in body
                            if isinstance(part, ast.AnnAssign) and isinstance(part.target, ast.Name)
                        }
                        others = [
                            getattr(part, "name", type(part).__name__)
                            for part in body
                            if not (
                                isinstance(part, ast.AnnAssign)
                                or _is_a_member_s_rule(part)
                                or _is_preset(part)
                                or (speech and _speech_setting(part))
                                or _config_view(part, members)
                            )
                        ]
                        self.assertEqual(others, [])

    def test_a_vendor_s_class_takes_no_name_of_the_shared_class(self) -> None:
        """A member or a rule named as something the shared class defines
        would replace it: what decides a switch, what hides a value."""
        for vendor, module in sorted(package_modules().items()):
            with self.subTest(vendor=vendor):
                defined = defined_by_the_shared_classes(module.parent)
                for base in ("Config", "Provider"):
                    self.assertGreater(len(defined[base]), 5)
                if module.parent.name == LANGUAGE_MODELS:
                    self.assertGreaterEqual(defined["ManagedServer"], {"base_url", "start"})
                    self.assertGreaterEqual(
                        defined["ModelLibrary"],
                        {"prepare_model", "managed_models", "install_model", "remove_model"},
                    )
                tree = ast.parse(module.read_text(encoding="utf-8"))
                self.assertEqual(taken_from_the_shared_class(tree, defined), [])

    def test_a_vendor_s_module_of_the_binding_reads_no_environment(self) -> None:
        """A provider is built from its configuration and from the key it
        is given: a key or an endpoint read from the environment would be a
        configuration nobody stated."""
        for module in sorted((BINDING / "vendors").rglob("*.rs")):
            with self.subTest(module=module.name):
                text = module.read_text(encoding="utf-8")
                self.assertEqual(reading_the_environment(text), [])

    def test_a_vendor_s_module_enters_the_native_module_nowhere(self) -> None:
        """What guards an entry into the native module is written once: a
        vendor's module has no entry of its own to leave it out of."""
        for vendor, module in sorted(package_modules().items()):
            with self.subTest(module=module.name):
                reached = {
                    name for name in imports(module) if "_native" in name or "_process" in name
                }
                self.assertEqual(reached, set())
                self.assertNotIn("_native", module.read_text(encoding="utf-8"))
                tree = ast.parse(module.read_text(encoding="utf-8"))
                defined = {
                    node.name
                    for node in ast.walk(tree)
                    if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef)
                }
                self.assertEqual(defined & WRITTEN_ONCE, set(), vendor)
        for module in sorted(binding_modules().values()):
            with self.subTest(module=module.name):
                text = module.read_text(encoding="utf-8")
                kinds = "Image|Email|Sms|Rcs|Messenger|Telegram|Teams|Http|Discord|Buzz|Stt|Tts"
                kinds += "|Classifier|Realtime|Vision|RemoteVision|Media"
                self.assertRegex(text, rf"impl ({kinds})?Vendor for")
                # Nothing Python calls is declared there.
                self.assertNotIn("pyo3", text)
                self.assertNotIn("catch_unwind", text)


# A vendor's module of the package in the documented shape, and the lines of
# one of the binding: what each check is silent on.
SAMPLE = '''"""A sample."""

from __future__ import annotations

from typing import Any

from pydantic import SecretStr, field_validator
from roomkit.providers.sample import SampleConfig as RoomKitSampleConfig

from ._config import Config
from ._provider import Provider

__all__ = ["Sample", "SampleConfig"]


class SampleConfig(Config, vendor="sample", decided=(),
                   stands_for="roomkit.providers.sample.SampleConfig"):
    """A configuration."""

    api_key: SecretStr
    base_url: str | None = None
    extra_body: dict[str, Any] | None = None

    @field_validator("base_url")
    @classmethod
    def _as_given(cls, value: str | None) -> str | None:
        return value


class Sample(Provider[SampleConfig | RoomKitSampleConfig], config=SampleConfig):
    """A provider."""
'''
SAMPLE_OF_THE_BINDING = """
    // The environment's proxies are the client's to read.
    fn keyed(config: Self::Config, key: Option<String>) -> Result<Self::Provider, Failure> {
        Sample::new(config, key)
    }
"""
DEFINED = {"Config": {"_decide", "model_config", "model_post_init"}, "Provider": {"generate"}}
PROVIDER = "class Sample(Provider[SampleConfig | RoomKitSampleConfig], config=SampleConfig):"
CONFIGURATION = "class SampleConfig(Config, vendor="
RULE = "    def _as_given(cls, value: str | None) -> str | None:\n"


class ChecksBiteTests(unittest.TestCase):
    """Each check on a sample: silent on the documented shape, and finding
    each way out of it that a vendor's module was seen to take."""

    def written(self, old: str, new: str) -> ast.Module:
        """The sample with `new` where it holds `old`."""
        self.assertEqual(SAMPLE.count(old), 1, old)
        return ast.parse(SAMPLE.replace(old, new))

    def test_the_documented_shape_passes_each_check(self) -> None:
        tree = ast.parse(SAMPLE)
        classes = [node for node in tree.body if isinstance(node, ast.ClassDef)]
        self.assertEqual(imported_beyond_the_list(tree), [])
        self.assertEqual([kind_of(node) for node in classes], ["configuration", "provider"])
        self.assertEqual(taken_from_the_shared_class(tree, DEFINED), [])
        self.assertEqual(reading_the_environment(SAMPLE_OF_THE_BINDING), [])

    def test_an_import_beyond_the_list_is_found(self) -> None:
        shared = "from ._config import Config\n"
        at_the_top = [
            # The shared module whole, or a name of it that is no class of
            # the two: a handle to change the shared part through.
            "import package.kind._provider",
            "from . import _provider",
            "from package.kind import _provider",
            "from ._provider import _request",
            # What reads the process.
            "import os",
            "from os import environ",
            # A name of RoomKit that is no configuration.
            "from roomkit.providers.sample import SampleProvider",
            "from pydantic import *",
        ]
        for found in at_the_top:
            with self.subTest(found=found):
                tree = self.written(shared, f"{found}\n{shared}")
                self.assertEqual(imported_beyond_the_list(tree), [found])
        for found in ["import os", "from os import environ"]:
            with self.subTest(found=found, inside="a rule"):
                tree = self.written(RULE, f"{RULE}        {found}\n")
                self.assertEqual(imported_beyond_the_list(tree), [found])

    def test_speech_catalogues_and_events_are_only_data(self) -> None:
        self.assertTrue(_catalogue(ast.parse('VOICES = ("a", "b")').body[0]))
        self.assertFalse(_catalogue(ast.parse("VOICES = load()").body[0]))
        self.assertFalse(_catalogue(ast.parse("VOICES = frozenset({load()})").body[0]))
        self.assertFalse(_catalogue(ast.parse("VOICES = [1, 2]").body[0]))
        source = """
@dataclass(frozen=True, slots=True)
class Event:
    text: str | None = None
class Sample(TimelineProvider[C, Event], config=C, event=Event):
    pass
"""
        event, provider = ast.parse(source).body
        self.assertTrue(_timeline_event(event, [provider]))
        self.assertFalse(_timeline_event(event, []))
        event.body.append(ast.parse("def start(): pass").body[0])
        self.assertFalse(_timeline_event(event, [provider]))

    def test_configuration_views_only_read_declared_fields(self) -> None:
        def allowed(body: str) -> bool:
            node = ast.parse(f"@property\ndef api_url(self):\n    {body}").body[0]
            return _config_view(node, {"host"})

        self.assertTrue(allowed("return self.host"))
        self.assertFalse(allowed("return self.other"))
        self.assertFalse(allowed("return fetch(self.host)"))
        self.assertFalse(allowed("self.host = 'changed'"))

    def test_speech_settings_are_only_data(self) -> None:
        for name in ("urllib.request import urlopen", "base64 import *", "socket import socket"):
            tree = ast.parse(f"from {name}")
            self.assertEqual(imported_beyond_the_list(tree, speech=True), [f"from {name}"])
        for body in ("self.write()", "self.url = 'new'", "self.__dict__['host'] = 'new'"):
            self.assertFalse(
                _speech_setting(ast.parse(f"@property\ndef url(self): {body}").body[0])
            )
        nested = ast.parse('class Item(BaseModel, extra="forbid", frozen=True): pass').body[0]
        self.assertTrue(_frozen_setting(nested, {"Item"}))
        self.assertFalse(_frozen_setting(nested, set()))
        mutable = ast.parse('class Item(BaseModel, extra="forbid"): pass').body[0]
        self.assertFalse(_frozen_setting(mutable, {"Item"}))

    def test_presets_only_build_the_same_configuration(self) -> None:
        for expression in ("Other(key=key)", "cls(**values)", "cls(key=read())", "cls(key)"):
            with self.subTest(expression=expression):
                function = ast.parse(f"@classmethod\ndef demo(cls, key): return {expression}")
                self.assertFalse(_is_preset(function.body[0]))
        preset = ast.parse("@classmethod\ndef demo(cls, key): return cls(key=SecretStr(key))")
        self.assertTrue(_is_preset(preset.body[0]))

    def test_only_the_strict_extra_policy_is_accepted(self) -> None:
        for policy, expected in (('"forbid"', "configuration"), ('"allow"', None), ("other", None)):
            with self.subTest(policy=policy):
                statement = f'class C(Config, vendor="sample", extra={policy}): pass'
                node = ast.parse(statement).body[0]
                self.assertIsInstance(node, ast.ClassDef)
                self.assertEqual(kind_of(node), expected)

    def test_a_class_of_another_shape_is_found(self) -> None:
        others = {
            # A first base from elsewhere: `generate` would be that class's.
            PROVIDER: PROVIDER.replace("(Provider[", "(RoomKitSampleProvider, Provider["),
            CONFIGURATION: "class SampleConfig(Config, RoomKitSampleConfig, vendor=",
            "config=SampleConfig):": "config=SampleConfig, metaclass=Other):",
            "decided=()": "decided=(), **more",
            "(Provider[SampleConfig | RoomKitSampleConfig], ": "(Provider, ",
            "class Sample(Provider[": "class Sample(Other[",
            "class SampleConfig(Config, ": "class SampleConfig(Other, ",
            'vendor="sample", ': "",
        }
        for old, new in others.items():
            with self.subTest(new=new):
                tree = self.written(old, new)
                classes = [node for node in tree.body if isinstance(node, ast.ClassDef)]
                self.assertIn(None, [kind_of(node) for node in classes])

    def test_a_name_of_the_shared_class_is_found(self) -> None:
        taken = {
            # A member's rule of the allowed shape, named as what decides
            # the switches.
            "SampleConfig._decide": ("def _as_given(", "def _decide("),
            "SampleConfig.model_config": (
                "    api_key: SecretStr\n",
                "    api_key: SecretStr\n    model_config: dict[str, Any] = {}\n",
            ),
            "SampleConfig.model_post_init": ("def _as_given(", "def model_post_init("),
            "Sample.generate": (
                '    """A provider."""\n',
                '    """A provider."""\n\n    generate = None\n',
            ),
        }
        for found, (old, new) in taken.items():
            with self.subTest(found=found):
                tree = self.written(old, new)
                self.assertEqual(taken_from_the_shared_class(tree, DEFINED), [found])

    def test_a_reader_of_another_shape_is_found(self) -> None:
        reader = 'parse_sample_webhook = webhook_reader("sample", "*", "strict=True")'
        self.assertTrue(reads_a_webhook(ast.parse(reader).body[0], "sample"))
        others = [
            # Another vendor's reader, or what no shared maker makes.
            'parse_sample_webhook = webhook_reader("other")',
            'parse_sample_webhook = other_reader("sample")',
            # What runs as the module is imported: a name, a keyword, no text.
            "parse_sample_webhook = webhook_reader(SAMPLE)",
            'parse_sample_webhook = webhook_reader("sample", strict=True)',
            'parse_sample_webhook = webhook_reader("sample", 1)',
            'parse_sample_webhook = other = webhook_reader("sample")',
        ]
        for other in others:
            with self.subTest(other=other):
                self.assertFalse(reads_a_webhook(ast.parse(other).body[0], "sample"))

    def test_an_sms_provider_states_literals_alone(self) -> None:
        stated = 'class S(Provider[C], config=C, keys=("public_key=None",), mms="S"):\n    """."""'
        self.assertEqual(kind_of(ast.parse(stated).body[0]), "provider")
        others = [
            stated.replace('("public_key=None",)', "KEYS"),
            stated.replace('("public_key=None",)', '("public_key=None", KEY)'),
            stated.replace('mms="S"', "mms=MMS"),
            stated.replace('mms="S"', 'other="S"'),
        ]
        for other in others:
            with self.subTest(other=other):
                self.assertIsNone(kind_of(ast.parse(other).body[0]))

    def test_a_read_of_the_environment_is_found(self) -> None:
        built = "Sample::new(config, key)"
        reads = [
            'Sample::new(config, key.or_else(|| std::env::var("SAMPLE_API_KEY").ok()))',
            'Sample::new(config, key.or_else(|| env::var("SAMPLE_API_KEY").ok()))',
            'Sample::new(config, std::env::var_os("SAMPLE_API_KEY").map(read))',
            'Sample::new(config, option_env!("SAMPLE_API_KEY").map(str::to_owned))',
            'Sample::new(config, Some(env!("SAMPLE_API_KEY").to_owned()))',
        ]
        for read in reads:
            with self.subTest(read=read):
                written = SAMPLE_OF_THE_BINDING.replace(built, read)
                self.assertEqual(reading_the_environment(written), [read])
        self.assertEqual(reading_the_environment("use std::env;"), ["use std::env;"])


if __name__ == "__main__":
    unittest.main()
