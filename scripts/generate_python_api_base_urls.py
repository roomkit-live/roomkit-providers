#!/usr/bin/env python3
"""Write what RoomKit's Python decides of a table of API base URLs, for the HTTP crate's tests.

``validate_api_base_url`` guards the base URL a messaging provider sends its
credentials to: HTTPS, or plain HTTP to this machine only, and no user
information. Each case holds a URL and what Python answers: the URL taken,
without its trailing slashes, or the words of its ``ValueError``. The Rust
test ``python_api_base_urls`` replays the table and requires the same
answers.

It reads a URL as ``urllib.parse.urlparse`` does and asks no resolver: a
name is this machine only when it is one of three names, and an address only
when ``socket.inet_aton`` or ``ipaddress`` reads it as a loopback one.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/http_capture_requirements.txt`` (``make python-api-base-urls``). The
fixture records the RoomKit and Python versions it was written from.
"""

from __future__ import annotations

import json
import platform
from pathlib import Path
from typing import Any

import roomkit
from capture_pins import pins_header, roomkit_source
from roomkit.providers.url_safety import validate_api_base_url

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/http_capture_requirements.txt"
FIXTURE = REPOSITORY / "crates/roomkit-providers-http/tests/fixtures/python_api_base_urls.json"

URLS = [
    # A vendor's host, over HTTPS.
    "https://api.sendgrid.com/v3/mail/send",
    "https://sandbox.example.com",
    "https://sandbox.example.com/",
    "https://sandbox.example.com/v1//",
    "https://sandbox.example.com/send?region=eu",
    "https://sandbox.example.com/send#part",
    "https://sandbox.example.com:8443/send",
    "HTTPS://Example.COM/Send/",
    "https://ex%61mple.com",
    "https://bücher.example",
    "https://xn--bcher-kva.example",
    "https://localhost:99999",
    # This machine, over plain HTTP.
    "http://127.0.0.1:8401",
    "http://127.0.0.1:8401/",
    "http://localhost:8401/",
    "http://LOCALHOST:8401",
    "http://localhost.",
    "http://localhost..",
    "http://ip6-localhost",
    "http://ip6-loopback/v1",
    "http://[::1]:8401",
    "http://[0:0:0:0:0:0:0:1]",
    "http://[::ffff:127.0.0.1]",
    "http://127.1:8401",
    "http://127.0.0.1.",
    "http://127.255.255.255",
    "http://2130706433",
    "http://0x7f.1",
    "http://0177.0.0.1",
    "http://017700000001",
    "http://127.0.0.1 x/",
    "http://localhost:99999",
    "http://localhost:port",
    # Plain HTTP elsewhere.
    "http://api.example.com",
    "http://10.0.0.5:8401",
    "http://0",
    "http://0.0.0.0",
    "http://[::]",
    "http://[::2]",
    "http://128.0.0.1",
    "http://localhost.example.com",
    "http://sub.localhost",
    "http://localhost.localdomain",
    "http://[v1.fe]/",
    "http://[vz.fe]/",
    "http://[1.2.3.4]/",
    "http://[::1%eth0]/",
    "http://[::1%]/",
    "http://[::1]x/",
    "http://[::1]:8401x/",
    "http://a[::1]/",
    "http://0x/",
    "http://08/",
    "http://0x7f.0.0.1x/",
    "http://1.2.3.4.5/",
    "http://127.0.0.1\x0bx/",
    "http://127.0.0.1\x00/",
    "http://4294967296/",
    "http://127.16777216/",
    # User information.
    "https://user:pass@api.example.com",
    "https://user@api.example.com",
    "https://:pass@api.example.com",
    "https://@api.example.com",
    "http://localhost@evil.example",
    "http://evil.example@localhost",
    # Neither a scheme nor a host.
    "api.twilio.com",
    "api.twilio.com/send",
    "//api.example.com/send",
    "https:api.example.com",
    "https:///send",
    "https://",
    "",
    "ftp://127.0.0.1",
    "ws://localhost/",
    "1http://localhost",
    "http://[::1",
    "http://::1]/",
    "http://[not-an-address]/",
    # Credentials in brackets, or a password's tail after an unencoded "@"
    # and "[", read as a host in brackets: urllib's refusal repeats it,
    # which RoomKit masks (RMK-2484). One holds a character Python's repr()
    # escapes.
    "https://[user:s3cret]/",
    "https://user:p@[ss:s3cret]/",
    "https://[s3c\u00a0ret]/",
    # Spaces and controls, which the parser strips or keeps.
    " https://api.example.com",
    "https://api.example.com ",
    "https://api.example.com\n/send",
    "\thttp://localhost:8401",
    "https://api.exa mple.com",
    # A character NFKC turns into a delimiter: urllib's refusal names the
    # whole authority, which RoomKit masks.
    "https://user\uff20name@api.example.com",
]


def decided(url: str) -> dict[str, Any]:
    try:
        return {"url": url, "taken": validate_api_base_url(url)}
    except ValueError as refused:
        return {"url": url, "refused": str(refused)}


def main() -> None:
    pinned = pins_header(PINS_FILE)
    commit, dirty = roomkit_source()
    fixture = {
        "generator": "scripts/generate_python_api_base_urls.py",
        "roomkit_version": roomkit.__version__,
        "roomkit_commit": commit,
        "roomkit_dirty": dirty,
        "python_version": platform.python_version(),
        **pinned,
        "cases": [decided(url) for url in URLS],
    }
    FIXTURE.parent.mkdir(parents=True, exist_ok=True)
    FIXTURE.write_text(json.dumps(fixture, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    refused = sum("refused" in case for case in fixture["cases"])
    print(f"Wrote {FIXTURE.relative_to(REPOSITORY)}: {len(URLS)} URLs, {refused} refused")


if __name__ == "__main__":
    main()
