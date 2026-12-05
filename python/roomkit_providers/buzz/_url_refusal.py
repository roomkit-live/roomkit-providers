"""RoomKit's masking of a URL's user information and of the pieces of a
URL a parser's refusal repeats, copied word for word from RoomKit, where it
is private (``roomkit.providers._url_refusal``, and ``exception_text`` of
``roomkit.providers.utils``): a Buzz source's words of a failure and a Buzz
configuration's ``repr`` are RoomKit's source's and configuration's.

The package owns this copy rather than importing RoomKit's private names,
which move between RoomKit's commits (RMK-2397). The rule is RoomKit's as
written; only ``_url_refusals`` is changed, to look httpx2 up as RoomKit
looks httpx up. The helpers that open a client or a WebSocket through the
mask are left out, as the package opens none in Python. The tests
(``tests/python/test_buzz_source.py``) compare the copy's code with
RoomKit's, name by name, docstrings left out and ``_url_refusals`` apart,
and its results on the cases RoomKit's own tests name: a change of
RoomKit's rule turns them red until this copy follows.
"""

from __future__ import annotations

import http.client
import re
import string
import sys
import urllib.parse

# A URI scheme (RFC 3986 §3.1): what may come before "://".
_URI_SCHEME = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*")
# The signs a URI scheme is written with, and the letter it starts with.
_SCHEME_SIGNS = string.ascii_letters + string.digits + "+.-"
_LETTER = re.compile(r"[A-Za-z]")
# What ends the authority a text writes after a URL's "://", where its user
# information is read: a whitespace, "/", "?" or "#".
_USER_INFORMATION_END = re.compile(r"[\s/?#]")
# What ends the authority that follows a URL's "://".
_AUTHORITY_END = re.compile(r"[/?#]")
# A string as repr() writes it, in either quote.
_REPR = r"""'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*\""""
# A URL parser's refusals that repeat, as repr() writes it, the piece of the
# URL they cannot read, up to that piece: urllib's port that is no number,
# http.client's host where a sign of it is a control character (a proxy's,
# urllib's opener connecting through it), and httpx's 0.27 to 0.29
# (``httpx._urlparse``: a port, a host, a non-printable character).
_REFUSED_URL_PIECE = re.compile(
    r"(Port could not be cast to integer value as |Invalid port: "
    r"|URL can't contain control characters\. "
    r"|Invalid IPv[46] address: |Invalid IDNA hostname: "
    r"|Invalid non-printable ASCII character in URL(?: \w+ component)?, )"
    rf"(?:{_REPR})"
)
# urllib's refusal of a host in brackets in which no address reads, which
# ipaddress words: the host as repr() writes it, then these words. An
# unencoded "@" and "[" in a password leave its tail there.
_NOT_AN_ADDRESS = " does not appear to be an IPv4 or IPv6 address"
# A quote, and for each the head of a string repr() writes in it: the quote
# and what follows up to the quote that closes it, or up to where none can
# (a backslash before a line feed, the end of the text).
_QUOTE = re.compile("['\"]")
_REPR_HEAD = {quote: re.compile(rf"{quote}(?:[^{quote}\\]|\\.)*") for quote in "'\""}
# urllib's refusal of an authority NFKC turns a character of into a delimiter,
# which writes the authority between bare quotes, whatever it holds (a quote,
# a closing backslash): up to the last quote the words that end it follow on
# its line.
_NFKC_REFUSED = " contains invalid characters under NFKC normalization"
_NFKC_NETLOC = "netloc '"
_NFKC_CLOSING = f"'{_NFKC_REFUSED}"
# http.client's refusal of a port that is no number (a proxy's, written with
# no host, whose password reads as its port) writes the port between bare
# quotes, whatever it holds: a quote, a closing backslash, a line feed
# urllib's opener decoded. Nothing follows it in the refusal: up to the last
# quote of the text.
_NONNUMERIC_PORT = re.compile(r"nonnumeric port: '.*'", re.DOTALL)
# httpx's refusal of a proxy whose scheme it does not take writes the proxy's
# repr(): it masks a password it read as one, not the rest of a password an
# unencoded "/", "?" or "#" cut the authority on.
_UNKNOWN_PROXY_SCHEME = re.compile(rf"(Unknown scheme for proxy URL URL\()({_REPR})\)")


def exception_text(exc: BaseException) -> str:
    """An exception's words, or its type's name when it carries none.

    httpx's ``ReadError`` and ``ReadTimeout``, or a bare ``TimeoutError``,
    have an empty ``str()``: a failure reported by its text is never left
    without one.
    """
    return str(exc) or type(exc).__name__


def without_user_information(url: str) -> str:
    """*url* as written, without its user information: its scheme and
    ``://`` when they come first, then what follows its last ``@``. Whatever
    form it is written in (no scheme, a ``/`` or a tab in the password),
    nothing before its host is kept but a scheme."""
    head, at, host = url.rpartition("@")
    if not at:
        return url
    scheme, separator, _ = head.partition("://")
    return f"{scheme}://{host}" if separator and _URI_SCHEME.fullmatch(scheme) else host


def without_urls_user_information(text: str) -> str:
    """*text* with the user information of each URL it writes left out: what
    follows a scheme's ``://`` up to the last ``@`` before the authority ends
    (a whitespace, ``/``, ``?`` or ``#``), as :func:`without_user_information`
    takes the last ``@``.

    The text is read once, each ``://`` in turn: its time grows with its
    length (RMK-2525). The result is the substitution of
    ``([A-Za-z][A-Za-z0-9+.-]*://)[^\\s/?#]*@`` by its scheme, which took
    the square of the length of a run of a scheme's signs."""
    written: list[str] = []
    kept = 0
    # Where the scheme before the next "://" may start: past the last URL
    # left out, and past the last "://", which no scheme holds.
    start = 0
    separator = text.find("://")
    while separator >= 0:
        authority = separator + len("://")
        end = _USER_INFORMATION_END.search(text, authority)
        at = text.rfind("@", authority, len(text) if end is None else end.start())
        if at >= 0 and _ends_in_a_scheme(text[start:separator]):
            written.append(text[kept:authority])
            kept = start = at + 1
        else:
            start = authority
        separator = text.find("://", start)
    written.append(text[kept:])
    return "".join(written)


def _ends_in_a_scheme(head: str) -> bool:
    """Whether *head*, what a ``://`` follows, ends in a URI scheme: the
    run of a scheme's signs it ends in holds a letter, which a scheme starts
    with."""
    run = head[len(head.rstrip(_SCHEME_SIGNS)) :]
    return _LETTER.search(run) is not None


def without_refused_url_pieces(text: str) -> str:
    """*text* with the piece of a URL that urllib, http.client or httpx
    repeats when it cannot read it written ``'***'``, their words kept.

    An unencoded ``/``, ``?``, ``#`` or ``@`` in a password moves where the
    parser cuts the URL, and the piece it then refuses (``Invalid port:
    's3cr'``) may be part of the password; a proxy written with no host has
    its password read as the port, which http.client repeats between bare
    quotes, a character NFKC turns into a delimiter (a fullwidth at sign,
    U+FF20) makes urllib name the whole authority, and
    credentials in brackets, or a password's tail after an unencoded ``@``
    and ``[``, read as a host in brackets, which urllib repeats when no
    address reads in it (``'user:s3cret' does not appear to be an IPv4 or
    IPv6 address``) and http.client when a sign of it is a control
    character. Every such refusal is masked, whatever URL it names: nothing
    is guessed about what is a secret. A proxy whose scheme httpx refuses is
    named without its user information.

    Run it before :func:`without_urls_user_information`, on the parser's own
    words: a password holding ``://`` reads as a scheme to that one, which
    would leave the password's head before it.
    """
    text = _REFUSED_URL_PIECE.sub(r"\1'***'", text)
    text = _without_not_an_address(text)
    text = _without_nfkc_refused_netloc(text)
    text = _NONNUMERIC_PORT.sub("nonnumeric port: '***'", text)
    return _UNKNOWN_PROXY_SCHEME.sub(_proxy_without_user_information, text)


def _without_not_an_address(text: str) -> str:
    """*text* with each host urllib names as no address written ``'***'``:
    a string as ``repr()`` writes it, then ipaddress's words, as the
    leftmost string ending right before the words would match it.

    Each quote is read once (RMK-2525). A quote within a string read from an
    earlier quote of its kind is one that string escaped: the string read
    from it ends where that one does, and is not read again."""
    written: list[str] = []
    kept = 0
    # For each quote, where the last string read from one of its kind ends.
    read_to = dict.fromkeys("'\"", 0)
    quote = _QUOTE.search(text)
    while quote is not None:
        start, sign = quote.start(), quote.group()
        if start >= read_to[sign]:
            # The head always reads, from the quote it opens with.
            head = _REPR_HEAD[sign].match(text, start)
            read_to[sign] = closing = len(text) if head is None else head.end()
            if text.startswith(sign + _NOT_AN_ADDRESS, closing):
                written.append(f"{text[kept:start]}'***'{_NOT_AN_ADDRESS}")
                kept = closing + len(sign + _NOT_AN_ADDRESS)
                quote = _QUOTE.search(text, kept)
                continue
        quote = _QUOTE.search(text, start + 1)
    written.append(text[kept:])
    return "".join(written)


def _without_nfkc_refused_netloc(text: str) -> str:
    """*text* with the authority urllib names in refusing it under NFKC
    written ``'***'``: from ``netloc '`` up to the last quote the refusal's
    words follow on its line, as ``netloc '.*'`` then the words, a ``.``
    reading no line feed, would match it.

    Each line is read once (RMK-2525): a ``netloc '`` the words follow
    nowhere after it on its line leaves none after it there to mask."""
    written: list[str] = []
    kept = 0
    found = text.find(_NFKC_NETLOC)
    while found >= 0:
        line_end = text.find("\n", found)
        line_end = len(text) if line_end < 0 else line_end
        closing = text.rfind(_NFKC_CLOSING, found + len(_NFKC_NETLOC), line_end)
        if closing < 0:
            found = text.find(_NFKC_NETLOC, line_end)
            continue
        written.append(f"{text[kept:found]}netloc '***'{_NFKC_REFUSED}")
        kept = closing + len(_NFKC_CLOSING)
        found = text.find(_NFKC_NETLOC, kept)
    written.append(text[kept:])
    return "".join(written)


def _proxy_without_user_information(refusal: re.Match[str]) -> str:
    quote, url = refusal[2][0], refusal[2][1:-1]
    return f"{refusal[1]}{quote}{without_user_information(url)}{quote})"


def masked_url_refusal(failure: Exception) -> Exception | None:
    """A copy of *failure*, of its class, without the URL pieces it repeats,
    when it is a URL parser's refusal: urllib's ``ValueError``, http.client's
    ``InvalidURL``, the ``InvalidURL`` of httpx2 or httpx, or httpx2's
    ``ValueError`` for a proxy's scheme, with :func:`without_refused_url_pieces`
    applied; websockets' ``InvalidProxy`` or ``InvalidURI``, which repeat the
    URL they refuse, with :func:`without_unread_user_information` applied to
    it. ``None`` for any other exception, and for a refusal that repeats no
    piece.
    """
    refusal = type(failure)
    websockets_fields = _websockets_refusals().get(refusal)
    if refusal in _url_refusals():
        masked = refusal(without_refused_url_pieces(str(failure)))
    elif websockets_fields is not None:
        # Read by name: one built with keywords has no args.
        url, words = (getattr(failure, field) for field in websockets_fields)
        masked = refusal(without_unread_user_information(url), words)
    else:
        return None
    return None if str(masked) == str(failure) else masked


def _url_refusals() -> tuple[type[Exception], ...]:
    """The classes :func:`masked_url_refusal` copies: exactly these, each
    built from its message alone. httpx2 and httpx are read only if already
    imported: their ``InvalidURL`` cannot be raised otherwise."""
    # Changed: RoomKit imports httpx2, its base dependency only after 0.118
    # (RMK-2380); RoomKit 0.118, in the package's range, lacks it.
    refusals = (ValueError, http.client.InvalidURL)
    found = (getattr(sys.modules.get(name), "InvalidURL", None) for name in ("httpx2", "httpx"))
    return (*refusals, *(refusal for refusal in found if refusal is not None))


# websockets' refusals of a proxy and of a URI, each built from the URL it
# refuses and its words: the attributes that hold them.
_WEBSOCKETS_REFUSALS = {"InvalidProxy": ("proxy", "msg"), "InvalidURI": ("uri", "msg")}


def _websockets_refusals() -> dict[type[Exception], tuple[str, str]]:
    """websockets' refusals, each with the attributes that hold the URL it
    refuses and its words: looked up only once websockets is imported, as
    httpx's is."""
    exceptions = sys.modules.get("websockets.exceptions")
    found = (
        (getattr(exceptions, name, None), fields) for name, fields in _WEBSOCKETS_REFUSALS.items()
    )
    return {refusal: fields for refusal, fields in found if refusal is not None}


def without_unread_user_information(url: str) -> str:
    """*url* without a password, for a refusal that repeats it whole. With
    an ``@``, its user information is left out
    (:func:`without_user_information`). With none, it is kept where it can
    only be an address (``http://proxy:8080``, ``http://proxy:8080/``,
    ``http://proxy/x``, ``http://[::1]/x``, ``proxy:3128``), and written
    ``***`` where it can hold a password:

    - after a scheme, ``scheme://***``: a port that does not read
      (``http://user:s3cret``), or a ``:`` where the host stands, outside
      an IPv6 address's brackets, followed by more than a lone ``/``. A
      password with no host, cut on an unencoded ``/``, ``?`` or ``#``,
      reads as a port then a path, a query or a fragment
      (``http://user:12/s3cret``, ``http://user:/s3cret``,
      ``http://user:12?s3cret``, ``http://:12/s3cret``,
      ``wss://user:12/s3cret#f``), which an address cannot be told from: a
      proxy, a relay or a redirect written with a port then a path, a
      query or a fragment (``http://127.0.0.1:8080/x``, which websockets
      refuses, ``ws://127.0.0.1:7777/relay#f``, ``http://[::1]:8080/x``)
      is written ``scheme://***`` too, the refusal's words kept;
    - ``***`` for a URL with no scheme before its ``://``
      (``user:s3cret://x``), and for one with no ``://`` that holds a
      ``/``, ``?`` or ``#`` or whose port does not read (``user:s3cret``)."""
    if "@" in url:
        return without_user_information(url)
    scheme, separator, rest = url.partition("://")
    if not separator:
        address = not any(sign in url for sign in "/?#") and _port_reads(f"//{url}")
        return url if address else "***"
    if not _URI_SCHEME.fullmatch(scheme):
        return "***"
    host = _AUTHORITY_END.split(rest, maxsplit=1)[0]
    cut = ":" in _past_ipv6_address(host) and rest[len(host) :] not in ("", "/")
    return f"{scheme}://***" if cut or not _port_reads(url) else url


def _past_ipv6_address(host: str) -> str:
    """*host* past the IPv6 address it opens with in brackets, whose ``:``
    are no port's: what follows its first ``]``; *host* whole otherwise."""
    _, bracket, after = host.partition("]")
    return after if host.startswith("[") and bracket else host


def _port_reads(url: str) -> bool:
    """Whether urllib reads *url*'s port, or finds none."""
    try:
        urllib.parse.urlsplit(url).port  # noqa: B018 - reading it is the check
    except ValueError:
        return False
    return True
