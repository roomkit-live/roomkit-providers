"""RoomKit's generic HTTP webhook provider: a room's messages posted as JSON
to the URL it is configured with, signed with HMAC-SHA256 when a secret is
set.

    from roomkit.channels import HTTPChannel
    from roomkit_providers.http.webhook import HTTPProviderConfig, WebhookHTTP

    config = HTTPProviderConfig(webhook_url="https://hooks.example.com/roomkit", secret=...)
    channel = HTTPChannel("webhook", provider=WebhookHTTP(config))

``WebhookHTTP`` is a RoomKit ``HTTPProvider``: it takes the place of
RoomKit's own ``WebhookHTTPProvider``, and a subclass shapes what it sends
by overriding ``build_payload`` and ``build_headers``, as it would
RoomKit's. ``parse_http_webhook`` reads what a caller posts to an
application's endpoint as RoomKit's function of the same name.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider, webhook_reader

__all__ = ["HTTPProviderConfig", "WebhookHTTP", "parse_http_webhook"]


class HTTPProviderConfig(
    Config,
    vendor="webhook",
    stands_for="roomkit.providers.http.HTTPProviderConfig",
    rewritten=("webhook_url",),
    urls=("webhook_url",),
    key="secret",
):
    """What the webhook provider is configured with: RoomKit's
    ``HTTPProviderConfig``.

    Attributes:
        webhook_url: The URL every message is posted to. It must name a
            public destination: a host that is this machine, or a name that
            resolves to a private, reserved or multicast address, is refused
            when the configuration is built, in the words of RoomKit's.
        secret: The key of the HMAC-SHA256 each body is signed with, in the
            ``X-RoomKit-Signature`` header; none signs nothing.
        timeout: The time, in seconds, a read or a write of an answer may
            take.
        connect_timeout: The time, in seconds, a connection may take.
        headers: Headers every request carries, after ``Content-Type``,
            which one of the same name replaces.

    ``repr`` never shows the secret, a header's value, or more of the URL
    than its scheme, its host and its port.
    """

    webhook_url: str
    secret: SecretStr | None = None
    timeout: float = 30.0
    connect_timeout: float = 5.0
    headers: dict[str, str] = Field(default_factory=dict)


if TYPE_CHECKING:
    from roomkit.providers.http import HTTPProviderConfig as RoomKitHTTPProviderConfig

    _Accepted = HTTPProviderConfig | RoomKitHTTPProviderConfig
else:
    _Accepted = HTTPProviderConfig


class WebhookHTTP(
    Provider[_Accepted],
    config=HTTPProviderConfig,
):
    """RoomKit's generic webhook, as a RoomKit HTTP provider: each message
    posted once, as RoomKit's envelope, to the configured URL. Any answer of
    success is a delivery, its id the answer's ``message_id``; a refusal is
    a failed result in RoomKit's words (``invalid_request``, ``auth_error``,
    ``rate_limit``, ``http_<status>``), and a request that got no answer a
    failed result in the client's words.

    ``config`` is this module's ``HTTPProviderConfig``, or RoomKit's own,
    for a host that moves from RoomKit's ``WebhookHTTPProvider``. It is read
    once, when the provider is built, where its URL is checked again; the
    URL's name is resolved again at each send, as RoomKit's provider
    resolves it at each send.
    """


parse_http_webhook = webhook_reader("webhook")
