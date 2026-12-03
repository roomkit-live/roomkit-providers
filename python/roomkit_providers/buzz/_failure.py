"""The words of a failure a Buzz source stands in error for, as RoomKit's
source writes them: what the host's parser or emit raised.

RoomKit's source runs every failure of its connection through one rule
(``_failure_text``), the host's among them: a URL's user information left
out, since the source's error is logged and a host may show it, and the
piece of a URL urllib names where it cannot read it masked.
"""

from __future__ import annotations

from roomkit.providers.utils import (
    exception_text,
    without_urls_user_information,
    without_user_information,
)

try:
    from websockets.exceptions import InvalidProxy, InvalidURI
except ImportError:  # websockets comes with buzzkit, not with this package
    # What websockets refuses: none can be raised without it.
    _REFUSED: dict[type[Exception], tuple[str, str]] = {}
else:
    # What websockets refuses, repeating the URL as written: the member
    # that holds it, and the words that follow it.
    _REFUSED = {
        InvalidProxy: ("proxy", "isn't a valid proxy"),
        InvalidURI: ("uri", "isn't a valid URI"),
    }

# urllib's words for a port that is no number, which it follows with the port.
_PORT_NOT_A_NUMBER = "Port could not be cast to integer value as"
# urllib's words for an authority NFKC turns a character of into a delimiter,
# which come after the authority itself.
_NFKC_REFUSED = " contains invalid characters under NFKC normalization"


def failure_text(exc: Exception) -> str:
    """The words of `exc`, as RoomKit's source writes a failure's: the user
    information of each URL they write left out, a URL websockets refuses
    written without it whatever its form, and urllib's refusal of a URL it
    cannot read masked."""
    for refused, (member, said) in _REFUSED.items():
        if isinstance(exc, refused):
            url = without_user_information(getattr(exc, member))
            text = f"{url} {said}: {getattr(exc, 'msg', '')}"
            break
    else:
        text = without_urls_user_information(exception_text(exc))
    return _without_urllib_refusal(text)


def _without_urllib_refusal(text: str) -> str:
    """`text` without the part of a URL urllib names when it cannot read it:
    a password urllib reads as a port that is no number, an authority NFKC
    breaks. Those two messages are rewritten, whichever URL they name; any
    other text is left alone."""
    if text.startswith(_PORT_NOT_A_NUMBER):
        return f"{_PORT_NOT_A_NUMBER} '***'"
    if text.startswith("netloc ") and text.endswith(_NFKC_REFUSED):
        return f"netloc '***'{_NFKC_REFUSED}"
    return text
