"""Native providers can run against the SDK contracts alone."""

import subprocess
import sys
import unittest


class ConfigAutonomy(unittest.TestCase):
    def test_native_configuration_does_not_require_sdk_vendor_exports(self) -> None:
        # A fresh interpreter keeps imports from other tests out of the proof.
        result = subprocess.run(
            [sys.executable, "-c", _WITHOUT_VENDORS],
            text=True,
            capture_output=True,
            timeout=90,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)


_WITHOUT_VENDORS = """
import builtins
import importlib
import pkgutil
import sys
import roomkit

original = builtins.__import__

def contracts(name, globals=None, locals=None, fromlist=(), level=0):
    caller = (globals or {}).get("__name__", "")
    if caller.startswith("roomkit_providers") and name.startswith("roomkit."):
        for member in fromlist or ():
            if member.endswith("Config") or member in {
                "GeminiClassifier", "JevClassifier", "OpenAIClassifier", "SystemOneClassifier"
            }:
                raise ImportError(f"{caller} still requires {name}.{member}")
    return original(name, globals, locals, fromlist, level)

builtins.__import__ = contracts
for vendor in ("openai", "llamacpp", "gemini", "anthropic", "elasticemail"):
    sys.modules[f"roomkit.providers.{vendor}"] = None

import roomkit_providers
for module in pkgutil.walk_packages(roomkit_providers.__path__, "roomkit_providers."):
    importlib.import_module(module.name)

from roomkit_providers.llm.openai import OpenAI, OpenAIConfig
from roomkit_providers.llm.llamacpp import LlamaCppConfig
from roomkit_providers.tts.phonon import PhononTTSConfig, PhononTTSProvider

config = OpenAIConfig(api_key="local", model="local")
OpenAI(config)
sys.modules["roomkit.voice.tts.phonon"] = None
try:
    PhononTTSProvider(config)
except TypeError:
    pass
else:
    raise AssertionError("the TTS provider accepted a chat configuration")
PhononTTSConfig(language="fr")
LlamaCppConfig(model="local", variant="linux-x64-cpu")
try:
    LlamaCppConfig(model="local", variant="invalid")
except ValueError:
    pass
else:
    raise AssertionError("unknown llama.cpp variant accepted")
"""
