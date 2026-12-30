"""What every provider's configuration shares.

A provider's own module states the members of its configuration, and
nothing of what follows: how a configuration shows itself, what it refuses
when it is built, the switches its vendor decides from the model, and the
refusal of a forked child. They are written here once, so that no provider
can leave one out.
"""

from __future__ import annotations

import json
import sys
from collections.abc import Iterator, Mapping
from typing import Any, ClassVar, get_args
from urllib.parse import urlsplit

from pydantic import BaseModel, ConfigDict, SecretStr, model_validator

from .. import _native, _process
from ._failure import failing_as_roomkit

MASK = "**********"


def shown_url(url: str) -> str:
    """`url` as it is shown: its scheme, its host and its port. A user and a
    password, a path and a query may each hold a credential, and a URL that
    does not read is not shown at all."""
    try:
        read = urlsplit(url)
        host, port = read.hostname, read.port
    except ValueError:
        return MASK
    if not read.scheme or host is None:
        return MASK
    host = f"[{host}]" if ":" in host else host
    return f"{read.scheme}://{host}" + ("" if port is None else f":{port}")


# The entry of the native module that reads a vendor's configuration, by
# the kind of provider the vendor is one of: a vendor of one kind may hold
# the name of a vendor of another.
_FORM_ENTRIES = {
    "llm": "config_form",
    "email": "email_config_form",
    "sms": "sms_config_form",
    "rcs": "rcs_config_form",
    "messenger": "messenger_config_form",
    "telegram": "telegram_config_form",
    "teams": "teams_config_form",
    "http": "http_config_form",
    "discord": "discord_config_form",
    "buzz": "buzz_config_form",
}


class Config(BaseModel):
    """A provider's configuration: a pydantic model of its members.

    A provider's module derives its configuration from this class and
    states its members, its key among them where it has one: ``api_key``, a
    ``SecretStr``, which may be optional, or the member ``key`` names. A
    provider that takes no key states no such member. The class statement
    says what follows beside the members::

        class VendorConfig(
            Config,
            vendor="vendor",
            stands_for="roomkit.providers.vendor.VendorConfig",
            decided=("a_switch",),
            rewritten=("an_endpoint",),
            urls=("an_endpoint",),
            key="a_key_file",
        ):

    ``vendor`` is the name the native module holds the provider under;
    ``stands_for``, the public path of the SDK configuration which the
    provider takes in place of this one; ``decided``, the switches the
    vendor decides from the model on its own endpoint; ``rewritten``, the
    members the provider reads its own way, which take what its reading
    makes of them (an endpoint reduced to the one it asks); ``urls``, the
    members beside ``base_url`` that hold a URL; and ``key``, the member
    whose secret crosses to the native module apart from the JSON form,
    which writes it masked: ``api_key`` unless it says another. The last
    four may be left out.

    A kind of provider other than language models states its own
    configuration, which its vendors derive theirs from and which names no
    vendor (``class Config(SharedConfig, kind="email")``): it says which
    entries of the native module read its vendors' configurations.

    What every configuration then does:

    - ``repr`` never shows a key, which is a ``SecretStr`` or the class is
      refused, the value of any member of a mapping (a header, a member of
      a request's body), nor more of ``base_url`` or of a member of
      ``urls`` than its scheme, its host and its port;
    - a refusal says what is refused and never shows the value given,
      which may be a secret;
    - a ``base_url`` Python's URL reader refuses is refused when the
      configuration is built, as RoomKit's configurations refuse it;
    - each switch of ``_decided`` left unset is decided when the
      configuration is built, by the provider's own rule, in native code;
    - each member of ``_rewritten`` takes, when the configuration is
      built, what the provider's own reading makes of it, in native code;
      a value the reading refuses is refused;
    - a process forked after its parent's first call is refused before
      anything is read.
    """

    model_config = ConfigDict(hide_input_in_errors=True)

    _vendor: ClassVar[str]
    _stands_for: ClassVar[str | None] = None
    _decided: ClassVar[frozenset[str]] = frozenset()
    _rewritten: ClassVar[frozenset[str]] = frozenset()
    _urls: ClassVar[frozenset[str]] = frozenset({"base_url"})
    _key: ClassVar[str] = "api_key"
    _kind: ClassVar[str] = "llm"
    """The kind of provider the vendor is one of: a kind's own
    configuration, which its vendors derive theirs from, says which."""

    def __init__(self, /, **data: Any) -> None:
        if _process.forked():
            # The refusal's traceback shows this frame: it holds nothing of
            # what was given.
            data = {}
            _process.enter()
        super().__init__(**data)

    def __init_subclass__(
        cls,
        *,
        vendor: str | None = None,
        kind: str | None = None,
        stands_for: str | None = None,
        decided: tuple[str, ...] = (),
        rewritten: tuple[str, ...] = (),
        urls: tuple[str, ...] = (),
        key: str = "api_key",
        **kwargs: Any,
    ) -> None:
        # What the class statement says is read once the members are known,
        # below.
        super().__init_subclass__(**kwargs)

    @classmethod
    def __pydantic_init_subclass__(
        cls,
        *,
        vendor: str | None = None,
        kind: str | None = None,
        stands_for: str | None = None,
        decided: tuple[str, ...] = (),
        rewritten: tuple[str, ...] = (),
        urls: tuple[str, ...] = (),
        key: str = "api_key",
        **kwargs: Any,
    ) -> None:
        super().__pydantic_init_subclass__(**kwargs)
        if kind is not None:
            # A kind's own configuration, which no vendor's is yet.
            if vendor is not None:
                raise TypeError("a kind's configuration names no vendor")
            if kind not in _FORM_ENTRIES:
                raise TypeError(f"the native module reads no configuration of the kind {kind!r}")
            cls._kind = kind
            return
        # A configuration derived from a provider's keeps that provider's key.
        named = key if vendor is not None else cls._key
        held = cls.model_fields.get(named)
        # A key masks itself wherever a configuration shows: stated, or left
        # out by one that states none.
        if held is not None and held.annotation is not SecretStr:
            stated = set(get_args(held.annotation))
            if stated != {SecretStr, type(None)}:
                raise TypeError(f"a configuration holds its key as a SecretStr ({named})")
        if vendor is None:
            # A configuration derived from a provider's is that provider's.
            if not hasattr(cls, "_vendor"):
                raise TypeError("a configuration names the provider it configures (vendor=...)")
            return
        unknown = sorted(set(decided) - set(cls.model_fields))
        if unknown:
            raise TypeError(f"a configuration decides only its own members, not {unknown}")
        named_key = {key} - {"api_key"}
        unknown = sorted((set(rewritten) | set(urls) | named_key) - set(cls.model_fields))
        if unknown:
            raise TypeError(f"a configuration names only its own members, not {unknown}")
        cls._vendor, cls._stands_for, cls._decided = vendor, stands_for, frozenset(decided)
        cls._rewritten, cls._urls = frozenset(rewritten), frozenset({"base_url", *urls})
        cls._key = key

    @classmethod
    def _accepts_sdk(cls, value: object, *, subclasses: bool = False) -> bool:
        """Recognize an existing SDK instance without loading any vendor for native use."""
        if not cls._stands_for:
            return False
        path, _, name = cls._stands_for.rpartition(".")
        # A genuine instance already has its package loaded. Check the public
        # export by identity, including when the SDK re-exports it lazily.
        package = sys.modules.get(path)
        if package is None:
            return False
        expected = vars(package).get(name)
        if expected is None:
            # Looking up an unrelated object must not trigger a lazy SDK import.
            candidates = type(value).__mro__ if subclasses else (type(value),)
            if not any(
                vars(module).get(name) in candidates
                for key, module in tuple(sys.modules.items())
                if key.startswith(path + ".") and module is not None
            ):
                return False
            expected = getattr(package, name, None)
        if not isinstance(expected, type):
            return False
        return isinstance(value, expected) if subclasses else type(value) is expected

    def model_post_init(self, context: Any, /) -> None:
        """Refuse a base URL that does not read, then decide the switches
        the vendor decides from the model, each unless it was stated."""
        for field in sorted(type(self)._urls):
            value = getattr(self, field, None)
            if not isinstance(value, str):
                continue
            try:
                urlsplit(value.strip())
            except ValueError as error:
                # Never echo urllib's message. It may quote the full authority.
                suffix = " (invalid under NFKC normalization)" if "NFKC" in str(error) else ""
                raise ValueError(f"{field} does not read as a URL{suffix}") from None
        unset = type(self)._decided - self.model_fields_set
        if unset:
            self._decide(unset)

    @model_validator(mode="after")
    def _rewrite(self) -> Config:
        """Take from the native module what the provider's own reading makes
        of the members of `_rewritten`. A value it refuses raises the
        reader's ValueError, which never repeats the value."""
        rewritten = type(self)._rewritten
        if not rewritten:
            return self
        _process.enter()
        asked = self.model_dump(mode="json")
        if type(self)._key in asked:
            # The key is no member the reading rewrites, and is not sent.
            asked[type(self)._key] = ""
        read = json.loads(type(self)._form(json.dumps(asked)))
        for name in sorted(rewritten):
            if getattr(self, name) != read[name]:
                setattr(self, name, read[name])
        return self

    @classmethod
    def _check_fields(cls, **values: str) -> None:
        """Validate a selection of fields while preserving Pydantic error locations."""
        _process.enter()
        cls._form(json.dumps(values))

    @classmethod
    def _form(cls, asked: str) -> str:
        """What the vendor's own reading makes of `asked`, a configuration's
        JSON form: read by the entries of the vendor's kind."""
        return getattr(_native, _FORM_ENTRIES[cls._kind])(cls._vendor, asked)

    def _decide(self, unset: frozenset[str]) -> None:
        """Take from the native module what the vendor decides of `unset`,
        the switches left unset, for this model behind this base URL."""
        _process.enter()
        members = type(self).model_fields
        asked = {name: getattr(self, name) for name in ("model", "base_url") if name in members}
        if type(self)._key in members:
            # The key decides nothing, and is not sent to decide.
            asked[type(self)._key] = ""
        with failing_as_roomkit():
            decided = json.loads(type(self)._form(json.dumps(asked)))
        for name in sorted(unset):
            if getattr(self, name) != decided[name]:
                setattr(self, name, decided[name])

    def __repr_args__(self) -> Iterator[tuple[str | None, Any]]:
        for name, value in super().__repr_args__():
            if isinstance(value, Mapping):
                value = dict.fromkeys(value, MASK)
            elif name in type(self)._urls and isinstance(value, str):
                value = shown_url(value)
            yield name, value


def secret_members(config: type[BaseModel]) -> list[str]:
    """The members of `config` that hold a secret: a ``SecretStr``, which
    may be optional. Each crosses to the native module apart from the JSON
    form, which writes it masked."""
    held = config.model_fields.items()
    return [
        name
        for name, member in held
        if member.annotation is SecretStr
        or set(get_args(member.annotation)) == {SecretStr, type(None)}
    ]


class Veiled:
    """A configuration held so that no frame shows it: what a traceback
    writes of a frame's locals is each one's ``repr``, and a configuration's
    may show a header's value or a URL's password.

    Nothing here binds a secret to a name where something can still raise:
    the key leaves as the object that masks it, which the native module
    opens, and the JSON form is handed on as it is written.
    """

    __slots__ = ("_held", "_own")

    def __init__(self, held: Any, own: type[Config]) -> None:
        self._held = held
        self._own = own

    def __repr__(self) -> str:
        return "<a configuration>"

    def taken(self) -> bool:
        """Whether the configuration is the provider's own, or RoomKit's of
        the same provider: one derived from either is another provider's."""
        return type(self._held) is self._own or self._own._accepts_sdk(self._held)

    def held(self) -> Any:
        return self._held

    def own(self) -> Config:
        """The configuration as the provider's own, whose ``repr`` shows no
        secret: RoomKit's is copied member by member, unchecked, since
        RoomKit checked it."""
        if type(self._held) is self._own:
            return self._held
        # Older SDKs lack some optional fields introduced by a newer
        # provider. Let the native configuration supply their defaults.
        fields = {
            name: getattr(self._held, name)
            for name, field in self._own.model_fields.items()
            if field.is_required() or hasattr(self._held, name)
        }
        return self._own.model_construct(_fields_set=set(fields), **fields)

    def token_source(self) -> Any:
        """The configuration's source of bearer tokens, or None where it
        names none, or has no such member."""
        return getattr(self._held, "token_source", None)

    def native(self, *, transport: bool = False) -> _native._Provider:
        """The native provider of the configuration, with the key it states,
        if it states one. A configuration that names a source of bearer
        tokens says so (the source itself answers each call), and one that
        states no key beside it crosses an empty one, which is never sent."""
        own = self.own()
        options = {"transport": True} if transport else {}
        if self.token_source() is None:
            key = getattr(own, type(own)._key, None)
            return _native.provider(self._own._vendor, own.model_dump_json(), key, **options)
        if getattr(own, type(own)._key, None) is None:
            own = own.model_copy(update={type(own)._key: SecretStr("")})
        key = getattr(own, type(own)._key, None)
        return _native.provider(
            self._own._vendor, own.model_dump_json(), key, token_source=True, **options
        )

    def native_email(self) -> _native._EmailProvider:
        """The native email provider of the configuration, with the key it
        states."""
        own = self.own()
        key = getattr(own, type(own)._key, None)
        return _native.email_provider(self._own._vendor, own.model_dump_json(), key)

    def native_sms(self, options: Mapping[str, Any]) -> _native._SmsProvider:
        """The native SMS provider of the configuration, with every secret it
        states, by member, and what its class takes beside it,
        ``options``."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.sms_provider(
            self._own._vendor, own.model_dump_json(), secrets, json.dumps(dict(options))
        )

    def native_rcs(self, options: Mapping[str, Any]) -> _native._RcsProvider:
        """The native RCS provider of the configuration, with every secret it
        states, by member, and what its class takes beside it,
        ``options``."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.rcs_provider(
            self._own._vendor, own.model_dump_json(), secrets, json.dumps(dict(options))
        )

    def native_messenger(self) -> _native._MessengerProvider:
        """The native Messenger provider of the configuration, with every
        secret it states, by member."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.messenger_provider(self._own._vendor, own.model_dump_json(), secrets)

    def native_telegram(self) -> _native._TelegramProvider:
        """The native Telegram provider of the configuration, with every
        secret it states, by member."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.telegram_provider(self._own._vendor, own.model_dump_json(), secrets)

    def native_teams(self) -> _native._TeamsProvider:
        """The native Teams provider of the configuration, with every secret
        it states, by member."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.teams_provider(self._own._vendor, own.model_dump_json(), secrets)

    def native_http(self, *, transport: bool = False) -> _native._HTTPProvider:
        """The native HTTP webhook provider of the configuration, with every
        secret it states, by member."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.http_provider(self._own._vendor, own.model_dump_json(), secrets, transport)

    def native_discord(self, channel_id: str, own_parser: bool) -> _native._DiscordGateway:
        """The native Discord gateway of the configuration, with every secret
        it states, by member, whose messages arrive on ``channel_id``, each
        handed unparsed where ``own_parser``."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.discord_gateway(
            self._own._vendor, own.model_dump_json(), secrets, channel_id, own_parser
        )

    def native_buzz(
        self,
        channel_id: str,
        relay_channel_id: str,
        kinds: list[int] | None,
        reactions: bool,
        own_parser: bool,
    ) -> _native._BuzzRelay:
        """The native Buzz relay source of the configuration, with every
        secret it states, by member, whose messages arrive on
        ``channel_id``, read from the relay channel ``relay_channel_id``, of
        ``kinds`` where named; each reaction handed on where ``reactions``,
        each event the parser would read handed unparsed where
        ``own_parser``."""
        own = self.own()
        secrets = {name: getattr(own, name) for name in secret_members(type(own))}
        return _native.buzz_relay(
            self._own._vendor,
            own.model_dump_json(),
            secrets,
            channel_id,
            relay_channel_id,
            kinds,
            reactions,
            own_parser,
        )

    def native_image(self, *, transport: bool = False) -> _native._ImageProvider:
        """The native image provider of the configuration, with the key it
        states."""
        own = self.own()
        key = getattr(own, type(own)._key, None)
        return _native.image_provider(self._own._vendor, own.model_dump_json(), key, transport)
