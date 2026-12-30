"""VoiceMeUp's SMS provider, on its ``queue_sms`` API.

    from roomkit.channels import SMSChannel
    from roomkit_providers.sms.voicemeup import VoiceMeUpConfig, VoiceMeUpSMS

    config = VoiceMeUpConfig(username=..., auth_token=..., from_number=...)
    channel = SMSChannel("sms", provider=VoiceMeUpSMS(config))

``VoiceMeUpSMS`` is a RoomKit ``SMSProvider``: it takes the place of
RoomKit's own ``VoiceMeUpSMSProvider``, its ``parse_inbound`` and its
``configure_mms`` included. ``extract_voicemeup_meta`` reads a webhook as
RoomKit's function of the same name.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Provider, webhook_meta_reader

__all__ = ["VoiceMeUpConfig", "VoiceMeUpSMS", "extract_voicemeup_meta"]


class VoiceMeUpConfig(
    Config,
    vendor="voicemeup",
    stands_for="roomkit.providers.voicemeup.VoiceMeUpConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
    key="auth_token",
):
    """What a VoiceMeUp provider is configured with: RoomKit's
    ``VoiceMeUpConfig``.

    Attributes:
        username: The user, which each request's form names.
        auth_token: The token, which each request's form carries.
        from_number: The number a message is sent from when its send names
            none.
        environment: ``sandbox`` for VoiceMeUp's sandbox host; any other for
            its production host.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        api_base_url: The API's host, the environment's unless given,
            without its trailing slashes; another one (a local fake under
            test) must be HTTPS, or HTTP on this machine only: the token
            rides every request.

    ``repr`` never shows the token.
    """

    username: str
    auth_token: SecretStr
    from_number: str
    environment: str = "production"
    timeout: float = 10.0
    connect_timeout: float = 5.0
    api_base_url: str | None = None

    @property
    def base_url(self) -> str:
        host = self.api_base_url or (
            "https://dev-clients.voicemeup.com"
            if self.environment == "sandbox"
            else "https://clients.voicemeup.com"
        )
        return f"{host}/api/v1.1/json/"


if TYPE_CHECKING:
    from roomkit.providers.voicemeup import VoiceMeUpConfig as RoomKitVoiceMeUpConfig

    _Accepted = VoiceMeUpConfig | RoomKitVoiceMeUpConfig
else:
    _Accepted = VoiceMeUpConfig


class VoiceMeUpSMS(Provider[_Accepted], config=VoiceMeUpConfig, mms="VoiceMeUp"):
    """VoiceMeUp, as a RoomKit SMS provider: a text, cut in parts of 1000
    characters, or a picture with its caption, sent from the channel's sender
    else the configuration's; a refusal and a request that got no answer are
    a failed result in RoomKit's words. VoiceMeUp signs no webhook: its
    ``verify_signature`` raises ``NotImplementedError``. ``parse_inbound``
    joins the two webhooks of a split MMS, as ``configure_mms`` says.

    ``config`` is this module's ``VoiceMeUpConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``VoiceMeUpSMSProvider``. It is read once,
    when the provider is built.
    """


extract_voicemeup_meta = webhook_meta_reader("voicemeup")
