"""Discord's objects as the fake of Discord serves them (``discord_fake.py``)
and the capture's cases send (``discord_cases.py``,
``discord_inbound_cases.py``): users, the bot's application, a guild and its
channels, members, messages and attachments, and the READY and GUILD_CREATE
of a session. Each is written as Discord's API documentation describes it,
with the members discord.py reads to build its own.
"""

from __future__ import annotations

from typing import Any

# The ids the objects carry: the bot (its user and its application),
# the application's owner, a guild, its channels (those that take no
# message among them: a forum, a media channel, a directory), a person,
# another bot.
BOT = "1300000000000000001"
OWNER = "1300000000000000002"
GUILD = "1300000000000000100"
CATEGORY = "1300000000000000110"
GENERAL = "1300000000000000111"
SUPPORT = "1300000000000000112"
FORUM = "1300000000000000113"
MEDIA = "1300000000000000114"
DIRECTORY = "1300000000000000115"
PERSON = "1300000000000000500"
OTHER_BOT = "1300000000000000600"

# Every instant an object carries: the fixture's clock.
INSTANT = "2026-01-01T00:00:00.000000+00:00"


def user(
    id: str, username: str, global_name: str | None = None, bot: bool = False
) -> dict[str, Any]:
    """A user object."""
    written: dict[str, Any] = {
        "id": id,
        "username": username,
        "discriminator": "0",
        "global_name": global_name,
        "avatar": None,
        "public_flags": 0,
        "avatar_decoration_data": None,
        "collectibles": None,
        "primary_guild": None,
    }
    if bot:
        written["bot"] = True
    return written


def bot_user() -> dict[str, Any]:
    """The bot's user, as ``GET /users/@me`` gives it."""
    return {
        **user(BOT, "roomkit-bot", bot=True),
        "flags": 0,
        "banner": None,
        "accent_color": None,
        "bio": "",
        "locale": "en-US",
        "mfa_enabled": False,
        "verified": True,
        "email": None,
    }


def application() -> dict[str, Any]:
    """The bot's application, as ``GET /oauth2/applications/@me`` gives it."""
    return {
        "id": BOT,
        "name": "RoomKit Bot",
        "icon": None,
        "description": "",
        "summary": "",
        "type": None,
        "is_monetized": False,
        "is_verified": False,
        "is_discoverable": False,
        "bot_public": True,
        "bot_require_code_grant": False,
        "verify_key": "0" * 64,
        "flags": 0,
        "hook": True,
        "redirect_uris": [],
        "interactions_endpoint_url": None,
        "role_connections_verification_url": None,
        "owner": user(OWNER, "owner"),
        "team": None,
        "approximate_guild_count": 1,
        "bot": user(BOT, "roomkit-bot", bot=True),
    }


def channel(
    id: str, type: int, name: str, parent_id: str | None = None, guild_id: str | None = GUILD
) -> dict[str, Any]:
    """A guild's channel: a text channel (0), a category (4), a directory
    (14), a forum (15) or a media channel (16)."""
    written: dict[str, Any] = {"id": id, "type": type, "name": name}
    if guild_id is not None:
        written["guild_id"] = guild_id
    written.update({"position": 0, "flags": 0, "parent_id": parent_id, "permission_overwrites": []})
    if type in (0, 15, 16):
        written.update(
            {"topic": None, "last_message_id": None, "rate_limit_per_user": 0, "nsfw": False}
        )
    if type in (15, 16):
        written.update(
            {
                "available_tags": [],
                "default_reaction_emoji": None,
                "default_thread_rate_limit_per_user": 0,
                "default_sort_order": None,
            }
        )
    if type == 15:
        written["default_forum_layout"] = 0
    return written


def dm_channel(id: str, recipient: dict[str, Any]) -> dict[str, Any]:
    """A direct message channel with ``recipient``."""
    return {"id": id, "type": 1, "last_message_id": None, "flags": 0, "recipients": [recipient]}


def member(
    who: dict[str, Any] | None = None, nick: str | None = None, roles: list[str] | None = None
) -> dict[str, Any]:
    """A guild member: of ``who``, or the partial member a message carries
    beside its author when ``who`` is ``None``."""
    written: dict[str, Any] = {} if who is None else {"user": who}
    written.update(
        {
            "nick": nick,
            "avatar": None,
            "banner": None,
            "roles": roles or [],
            "joined_at": INSTANT,
            "premium_since": None,
            "deaf": False,
            "mute": False,
            "flags": 0,
            "pending": False,
            "communication_disabled_until": None,
        }
    )
    return written


def role_everyone() -> dict[str, Any]:
    """The guild's @everyone role, whose id is the guild's."""
    return {
        "id": GUILD,
        "name": "@everyone",
        "color": 0,
        "hoist": False,
        "icon": None,
        "unicode_emoji": None,
        "position": 0,
        "permissions": "2248473465835073",
        "managed": False,
        "mentionable": False,
        "flags": 0,
    }


def guild_create(guild: dict[str, Any]) -> dict[str, Any]:
    """The GUILD_CREATE of ``guild``, a guild a case makes known: its id,
    name and channels. Its channels carry no ``guild_id``, as Discord sends
    them there."""
    channels = [
        {key: value for key, value in channel(**known).items() if key != "guild_id"}
        for known in guild["channels"]
    ]
    return {
        "id": guild["id"],
        "name": guild["name"],
        "icon": None,
        "splash": None,
        "discovery_splash": None,
        "banner": None,
        "description": None,
        "owner_id": OWNER,
        "afk_channel_id": None,
        "afk_timeout": 300,
        "verification_level": 1,
        "default_message_notifications": 1,
        "explicit_content_filter": 2,
        "mfa_level": 0,
        "nsfw_level": 0,
        "premium_tier": 0,
        "premium_subscription_count": 0,
        "premium_progress_bar_enabled": False,
        "preferred_locale": "en-US",
        "system_channel_id": None,
        "system_channel_flags": 0,
        "rules_channel_id": None,
        "public_updates_channel_id": None,
        "safety_alerts_channel_id": None,
        "vanity_url_code": None,
        "application_id": None,
        "max_members": 500000,
        "max_video_channel_users": 25,
        "features": [],
        "roles": [role_everyone()],
        "emojis": [],
        "stickers": [],
        "joined_at": INSTANT,
        "large": False,
        "unavailable": False,
        "member_count": 2,
        "members": [member(user(BOT, "roomkit-bot", bot=True))],
        "channels": channels,
        "threads": [],
        "presences": [],
        "voice_states": [],
        "stage_instances": [],
        "guild_scheduled_events": [],
        "soundboard_sounds": [],
    }


def ready(gateway: dict[str, Any]) -> dict[str, Any]:
    """The READY of a session: the bot, and each guild the case makes known,
    unavailable until its GUILD_CREATE."""
    return {
        "v": 10,
        "user": bot_user(),
        "guilds": [{"id": guild["id"], "unavailable": True} for guild in gateway["guilds"]],
        "session_id": "0123456789abcdef0123456789abcdef",
        "session_type": "normal",
        "resume_gateway_url": "wss://gateway-us-east1-b.discord.gg",
        "application": {"id": BOT, "flags": 0},
        "private_channels": [],
        "relationships": [],
        "presences": [],
        "guild_join_requests": [],
        "geo_ordered_rtc_regions": ["us-east"],
        "user_settings": {},
        "auth": {},
    }


def message(
    id: str,
    channel_id: str,
    author: dict[str, Any],
    content: str = "",
    **more: Any,
) -> dict[str, Any]:
    """A message object: the members every message carries, then ``more``."""
    return {
        "id": id,
        "type": 0,
        "channel_id": channel_id,
        "author": author,
        "content": content,
        "timestamp": INSTANT,
        "edited_timestamp": None,
        "tts": False,
        "mention_everyone": False,
        "mentions": [],
        "mention_roles": [],
        "attachments": [],
        "embeds": [],
        "pinned": False,
        "flags": 0,
        "components": [],
        **more,
    }


def attachment(id: str, filename: str, content_type: str | None, size: int) -> dict[str, Any]:
    """An attachment of a message, on Discord's CDN."""
    url = f"https://cdn.discordapp.com/attachments/{GENERAL}/{id}/{filename}"
    written: dict[str, Any] = {"id": id, "filename": filename, "size": size}
    written.update(
        {"url": url, "proxy_url": url.replace("cdn.discordapp.com", "media.discordapp.net")}
    )
    if content_type is not None:
        written["content_type"] = content_type
    return written
