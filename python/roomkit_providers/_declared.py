"""What a provider's class statement declares of its own, made into its
methods: the arguments its constructor and its signature check take beside
RoomKit's, each written as ``inspect`` writes a parameter, as the SMS and
RCS providers state them (``keys=``, ``verify=``).

A method made here takes exactly the parameters declared, with their
defaults, and refuses any other call with Python's ``TypeError``, as
RoomKit's provider of the vendor does; ``inspect`` reads its signature.
"""

from __future__ import annotations

import ast
import inspect
import json
from collections.abc import Callable
from typing import Any

from . import _process

_P = inspect.Parameter


def parameters(written: tuple[str, ...]) -> list[inspect.Parameter]:
    """The parameters `written` states, each as ``inspect`` writes one:
    ``name=default``, a literal default, and ``*`` before those that are
    keywords alone."""
    declared: list[inspect.Parameter] = []
    kind = _P.POSITIONAL_OR_KEYWORD
    for parameter in written:
        if parameter == "*":
            kind = _P.KEYWORD_ONLY
            continue
        name, equals, default = parameter.partition("=")
        if not equals:
            raise TypeError(f"a parameter a class states has a default ({parameter})")
        declared.append(_P(name, kind, default=ast.literal_eval(default)))
    return declared


def signature(first: list[str], *rest: inspect.Parameter) -> inspect.Signature:
    """A signature of the positional parameters `first`, then `rest`."""
    return inspect.Signature([_P(name, _P.POSITIONAL_OR_KEYWORD) for name in first] + list(rest))


def bound(declared: inspect.Signature, args: Any, kwargs: Any) -> dict[str, Any]:
    """The arguments `args` and `kwargs` give `declared`, defaults included:
    a call it refuses raises Python's ``TypeError``."""
    given = declared.bind(*args, **kwargs)
    given.apply_defaults()
    return dict(given.arguments)


def building(declared: inspect.Signature) -> Callable[..., None]:
    """The constructor of a class whose constructor takes `declared`: it
    hands the configuration and the rest to the instance's ``_build``."""

    def __init__(self: Any, *args: Any, **kwargs: Any) -> None:  # noqa: N807
        """Build the provider of ``config``, the provider's own
        configuration or RoomKit's of the same provider, with what its class
        takes beside it. The configuration is read once, here."""
        given = bound(declared, (self, *args), kwargs)
        given.pop("self")
        config = given.pop("config")
        self._build(config, given)

    __init__.__signature__ = declared  # type: ignore[attr-defined]
    return __init__


def verifying(declared: inspect.Signature) -> Callable[..., bool]:
    """The signature check of a class whose check takes `declared`: its
    arguments beside the payload and the signature cross to the native
    provider by name."""

    def verify_signature(self: Any, *args: Any, **kwargs: Any) -> bool:
        """Whether ``signature`` signs ``payload``, as the vendor checks it,
        the request's timestamp and the vendor's own arguments beside them;
        what it raises is what RoomKit's provider of the vendor raises."""
        given = bound(declared, (self, *args), kwargs)
        payload, signature_given = given.pop("payload"), given.pop("signature")
        given.pop("self")
        _process.start()
        return self._native.verify_signature(payload, signature_given, json.dumps(given))

    verify_signature.__signature__ = declared  # type: ignore[attr-defined]
    return verify_signature
