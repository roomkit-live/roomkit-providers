"""Local vision providers for RoomKit video pipelines."""

from importlib import import_module as _import_module

from .. import _native

# Keep the package-level imports in sync with the providers in this build.
__all__: list[str] = []
for _vendor in _native._vision_vendors:
    _module = _import_module(f".{_vendor}", __name__)
    for _name in _module.__all__:
        globals()[_name] = getattr(_module, _name)
        __all__.append(_name)
