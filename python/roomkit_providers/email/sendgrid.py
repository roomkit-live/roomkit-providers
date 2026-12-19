"""SendGrid's email provider, on its v3 Mail Send API.

    from roomkit.channels import EmailChannel
    from roomkit_providers.email.sendgrid import SendGrid, SendGridConfig

    channel = EmailChannel("email", provider=SendGrid(SendGridConfig(api_key=..., from_email=...)))

``SendGrid`` is a RoomKit ``EmailProvider``: it takes the place of RoomKit's
own ``SendGridProvider``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["SendGrid", "SendGridConfig"]


class SendGridConfig(
    Config,
    vendor="sendgrid",
    stands_for="roomkit.providers.sendgrid.SendGridConfig",
    rewritten=("base_url",),
):
    """What a SendGrid provider is configured with: RoomKit's
    ``SendGridConfig``.

    Attributes:
        api_key: The key, sent as a bearer token.
        from_email: The sender of a message whose channel names none.
        from_name: The sender's name.
        base_url: The Mail Send endpoint; another one (a local fake under
            test) must be HTTPS, or HTTP on this machine only: the key rides
            every request.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.

    ``repr`` never shows the key.
    """

    api_key: SecretStr
    from_email: str
    from_name: str | None = None
    base_url: str = "https://api.sendgrid.com/v3/mail/send"
    timeout: float = 30.0
    connect_timeout: float = 5.0


if TYPE_CHECKING:
    from roomkit.providers.sendgrid import SendGridConfig as RoomKitSendGridConfig

    _Accepted = SendGridConfig | RoomKitSendGridConfig
else:
    _Accepted = SendGridConfig


class SendGrid(Provider[_Accepted], config=SendGridConfig):
    """SendGrid, as a RoomKit email provider: a text is sent as plain text,
    a rich text as HTML, from the channel's sender else the configuration's;
    a refusal and a request that got no answer are a failed result in
    RoomKit's words.

    ``config`` is this module's ``SendGridConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``SendGridProvider``. It is read once,
    when the provider is built.
    """
