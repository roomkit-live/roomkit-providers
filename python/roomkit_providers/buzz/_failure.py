"""The words of a failure a Buzz source stands in error for, as RoomKit's
source writes them: what the host's parser or emit raised.

RoomKit's source runs every failure of its connection through one rule
(``_failure_text``), the host's among them: a URL's user information left
out, since the source's error is logged and a host may show it, a URL
websockets refuses written without its password whatever its form, and the
piece of a URL a parser repeats when it cannot read it masked. The rule is
the package's copy of RoomKit's (``_url_refusal``).
"""

from __future__ import annotations

from ._url_refusal import (
    exception_text,
    masked_url_refusal,
    without_refused_url_pieces,
    without_urls_user_information,
)


def failure_text(exc: Exception) -> str:
    """The words of `exc`, as RoomKit's source's ``_failure_text`` writes a
    failure's: websockets' refusal of a proxy or a relay URL copied without
    its password, then the piece of a URL a parser repeats written
    ``'***'``, and the user information of each URL left out."""
    text = exception_text(masked_url_refusal(exc) or exc)
    return without_urls_user_information(without_refused_url_pieces(text))
