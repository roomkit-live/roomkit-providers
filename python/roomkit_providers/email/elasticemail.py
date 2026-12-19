"""Elastic Email's provider, on its v2 API.

    from roomkit.channels import EmailChannel
    from roomkit_providers.email.elasticemail import ElasticEmail, ElasticEmailConfig

    provider = ElasticEmail(ElasticEmailConfig(api_key=..., from_email=...))
    channel = EmailChannel("email", provider=provider)

``ElasticEmail`` is a RoomKit ``EmailProvider``: it takes the place of
RoomKit's own ``ElasticEmailProvider``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["ElasticEmail", "ElasticEmailConfig"]


class ElasticEmailConfig(
    Config,
    vendor="elasticemail",
    stands_for="roomkit.providers.elasticemail.ElasticEmailConfig",
    rewritten=("base_url",),
):
    """What an Elastic Email provider is configured with: RoomKit's
    ``ElasticEmailConfig``.

    Attributes:
        api_key: The key, which the v2 API takes in each request's form.
        from_email: The sender of a message whose channel names none.
        from_name: The sender's name.
        is_transactional: Whether a message is sent as transactional.
        base_url: The send endpoint; another one (a local fake under test)
            must be HTTPS, or HTTP on this machine only.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.

    ``repr`` never shows the key.
    """

    api_key: SecretStr
    from_email: str
    from_name: str | None = None
    is_transactional: bool = True
    base_url: str = "https://api.elasticemail.com/v2/email/send"
    timeout: float = 30.0
    connect_timeout: float = 5.0


if TYPE_CHECKING:
    from roomkit.providers.elasticemail import ElasticEmailConfig as RoomKitElasticEmailConfig

    _Accepted = ElasticEmailConfig | RoomKitElasticEmailConfig
else:
    _Accepted = ElasticEmailConfig


class ElasticEmail(Provider[_Accepted], config=ElasticEmailConfig):
    """Elastic Email, as a RoomKit email provider: a text is sent as the
    form's text body, a rich text as its HTML body, from the channel's
    sender else the configuration's; a refusal and a request that got no
    answer are a failed result in RoomKit's words; an answer of success
    that does not read is a ``ProviderError``.

    ``config`` is this module's ``ElasticEmailConfig``, or RoomKit's own, for
    a host that moves from RoomKit's ``ElasticEmailProvider``. It is read
    once, when the provider is built.
    """
