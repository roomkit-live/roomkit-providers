"""Facebook's Messenger provider, on the Messenger Platform's Send API.

    from roomkit.channels import MessengerChannel
    from roomkit_providers.messenger.facebook import FacebookMessenger, MessengerConfig

    config = MessengerConfig(page_access_token=..., app_secret=...)
    channel = MessengerChannel("messenger", provider=FacebookMessenger(config))

``FacebookMessenger`` is a RoomKit ``MessengerProvider``: it takes the place
of RoomKit's own ``FacebookMessengerProvider``. ``parse_messenger_webhook``
reads a webhook as RoomKit's function of the same name.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_reader

__all__ = ["FacebookMessenger", "MessengerConfig", "parse_messenger_webhook"]


class MessengerConfig(
    Config,
    vendor="facebook",
    stands_for="roomkit.providers.messenger.MessengerConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
    key="page_access_token",
):
    """What a Facebook Messenger provider is configured with: RoomKit's
    ``MessengerConfig``.

    Attributes:
        page_access_token: The page's token, sent as a bearer token.
        app_secret: The app's secret, the key of a webhook's signature;
            without one, the check raises ``ValueError``.
        api_version: The Graph API's version, in the endpoint's path.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        api_base_url: The Graph API's host, without its trailing slashes;
            another one (a local fake under test) must be HTTPS, or HTTP on
            this machine only: the token rides every request.

    ``repr`` never shows the token or the secret.
    """

    page_access_token: SecretStr
    app_secret: SecretStr | None = None
    api_version: str = "v21.0"
    timeout: float = 30.0
    connect_timeout: float = 5.0
    api_base_url: str = "https://graph.facebook.com"

    @property
    def base_url(self) -> str:
        return f"{self.api_base_url}/{self.api_version}/me/messages"


if TYPE_CHECKING:
    from roomkit.providers.messenger import MessengerConfig as RoomKitMessengerConfig

    _Accepted = MessengerConfig | RoomKitMessengerConfig
else:
    _Accepted = MessengerConfig


class FacebookMessenger(
    Provider[_Accepted],
    config=MessengerConfig,
):
    """Facebook, as a RoomKit Messenger provider: a content's body sent to
    the Messenger user through the Send API. Attachments precede their
    captions. A refusal is a failed result
    as RoomKit's reads the Graph API's error, and a request that got no
    answer a failed result in RoomKit's words. Its ``verify_signature``
    checks a webhook's ``X-Hub-Signature-256`` with the app secret.

    ``config`` is this module's ``MessengerConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``FacebookMessengerProvider``. It is read
    once, when the provider is built.
    """


parse_messenger_webhook = webhook_reader("facebook", "entry", "messaging")
