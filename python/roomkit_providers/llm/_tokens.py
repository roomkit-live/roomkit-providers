"""A host's source of bearer tokens, answered for each call that sends a
request.

A configuration may name a source (``token_source``): an async callable that
returns the token a request sends in place of the key. The native provider
asks for a token before each try of each request, retries included; the asks
of one call cross to Python apart from its JSON, and are answered here, on
the loop that awaits the call, while it runs. No thread of the native module
runs Python.

A source that raises, or returns anything but a text that is not empty,
fails the request before anything is sent, finally, in RoomKit's words: a
``ProviderError`` it raised keeps its words, any other failure reads as "the
token source gave no token". The token goes from the source to the native
module and is held nowhere here.
"""

from __future__ import annotations

import asyncio
from collections.abc import Awaitable, Callable, Iterator
from contextlib import contextmanager, suppress

from roomkit.providers.ai import ProviderError

from .. import _native, _process
from ._failure import ProviderFailure

Source = Callable[[], Awaitable[str]]
"""A host's source of bearer tokens."""

_GAVE_NOTHING = "the token source gave no token"


class _Answering:
    """The asks of one call, and their answers: the source asked once for
    each, on the loop of the call."""

    def __init__(self, source: Source, label: str) -> None:
        self._source = source
        self.asks = _native._TokenAsks(label)
        # Why the source gave no token, the last time it gave none: its
        # words, and what it raised.
        self.refused: tuple[str, BaseException | None] | None = None
        self._answering = asyncio.get_running_loop().create_task(self._answer())

    async def _answer(self) -> None:
        """Answers each ask of the call until its asks are closed."""
        while True:
            _process.enter()
            ask = await self.asks.next()
            if ask is None:
                return
            try:
                given = ask.give(await self._source())
            except ProviderError as raised:
                ask.refuse()
                words = str(raised.args[0]) if raised.args else _GAVE_NOTHING
                self.refused = (words, raised)
            except Exception as raised:
                ask.refuse()
                self.refused = (_GAVE_NOTHING, raised)
            else:
                if not given:
                    self.refused = (_GAVE_NOTHING, None)

    def close(self) -> None:
        """Stops answering: an ask under way, or a later one, gives no
        token. Nothing is awaited: a call ends without waiting for its
        source, and a stream finalized once its loop is closed still
        closes its asks."""
        with suppress(RuntimeError):
            self._answering.cancel()
        if not _process.forked():
            self.asks.close()


@contextmanager
def answered(source: Source | None, label: str) -> Iterator[_native._TokenAsks | None]:
    """The asks of one call to hand the native module, answered from
    `source` while the call runs; None where the configuration names no
    source. A failure before the request, where the source gave no token,
    is the source's refusal, as RoomKit's provider raises it."""
    if source is None:
        yield None
        return
    answering = _Answering(source, label)
    try:
        yield answering.asks
    except ProviderFailure as failure:
        refused = answering.refused
        if refused is None or not failure.before_request:
            raise
        words, raised = refused
        refusal = ProviderError(
            words,
            retryable=False,
            provider=failure.provider,
            context_overflow=False,
            before_request=True,
        )
        raise refusal from raised
    finally:
        answering.close()


def asked_with(asks: _native._TokenAsks | None) -> dict[str, _native._TokenAsks]:
    """The keyword a native call takes the asks by, where there are any: a
    call of a provider that names no source is made as before."""
    return {} if asks is None else {"asks": asks}
