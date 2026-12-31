"""Microsoft Teams through the Bot Framework.

    from roomkit.channels import TeamsChannel
    from roomkit_providers.teams.botframework import BotFrameworkTeams, TeamsConfig

    config = TeamsConfig(app_id=..., app_password=...)
    channel = TeamsChannel("teams", provider=BotFrameworkTeams(config))

``BotFrameworkTeams`` is a RoomKit ``TeamsProvider``: it takes the place of
RoomKit's own ``BotFrameworkTeamsProvider``, without botbuilder. It keeps the
conversations it can send to in its ``conversation_store``, a
``roomkit_providers.teams.ConversationReferenceStore``, the host's own or an in-memory one; the
bot's token and the connector are the native provider's.
``parse_teams_webhook``, ``parse_teams_activity``, ``is_bot_added`` and
``parse_teams_reactions`` read an activity as RoomKit's functions of the
same names do.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import (
    Provider,
    activity_reader,
    bot_added_reader,
    reactions_reader,
    webhook_reader,
)

__all__ = [
    "BotFrameworkTeams",
    "TeamsConfig",
    "is_bot_added",
    "parse_teams_activity",
    "parse_teams_reactions",
    "parse_teams_webhook",
]


class TeamsConfig(
    Config,
    vendor="botframework",
    stands_for="roomkit.providers.teams.TeamsConfig",
    key="app_password",
):
    """What a Bot Framework Teams provider is configured with: RoomKit's
    ``TeamsConfig``. Exactly one mode of authentication is given: the app's
    client secret, or a certificate (its thumbprint and its private key, and
    the public certificate where Entra checks it by subject name), as
    RoomKit's configuration refuses otherwise, in its words.

    Attributes:
        app_id: The bot's app (client) id in Microsoft Entra.
        app_password: The client secret, for password authentication.
        tenant_id: The tenant the bot's tokens are asked of; ``common`` for a
            multi-tenant bot.
        certificate_thumbprint: The certificate's SHA-1 thumbprint, in
            hexadecimal.
        certificate_private_key: The certificate's private key, in PEM.
        certificate_public: The public certificate, in PEM, sent in the
            assertion so that Entra may check it by subject name and issuer.

    ``repr`` never shows the secret or the private key.
    """

    app_id: str
    app_password: SecretStr | None = None
    tenant_id: str = "common"
    certificate_thumbprint: str | None = None
    certificate_private_key: SecretStr | None = None
    certificate_public: str | None = None


if TYPE_CHECKING:
    from roomkit.providers.teams import TeamsConfig as RoomKitTeamsConfig

    _Accepted = TeamsConfig | RoomKitTeamsConfig
else:
    _Accepted = TeamsConfig


class BotFrameworkTeams(
    Provider[_Accepted],
    config=TeamsConfig,
):
    """The Bot Framework, as a RoomKit Teams provider: RoomKit's
    ``BotFrameworkTeamsProvider``, without botbuilder. A message is posted
    where botbuilder posts it, a thread's reply to the thread's first
    message; a conversation is started and a roster read as RoomKit's are;
    a request's token is checked as botbuilder's adapter checks it.

    ``config`` is this module's ``TeamsConfig``, or RoomKit's own, for a host
    that moves from RoomKit's provider. It is read once, when the provider
    is built. ``conversation_store`` keeps the conversations the provider
    can send to: an ``InMemoryConversationReferenceStore`` unless given.
    """


parse_teams_webhook = webhook_reader("botframework")
parse_teams_activity = activity_reader("botframework")
is_bot_added = bot_added_reader("botframework")
parse_teams_reactions = reactions_reader("botframework")
