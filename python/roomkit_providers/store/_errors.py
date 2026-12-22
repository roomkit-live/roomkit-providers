"""Translate the native store's refusals to the public SDK exceptions."""

from sqlite3 import IntegrityError

from roomkit import (
    AddressLinkedError,
    EventIndexTakenError,
    EventNotFoundError,
    IdempotencyKeyTakenError,
    IdentityNotFoundError,
    ParticipantExistsError,
    ParticipantNotFoundError,
    RoomAlreadyExistsError,
    RoomNotFoundError,
    TaskNotFoundError,
)


class PostgresSchemaError(RuntimeError):
    """The database needs an explicit schema migration."""


class SQLiteSchemaError(RuntimeError):
    """The SQLite file uses a schema this store cannot open."""


ERRORS: dict[str, type[Exception]] = {
    "room_exists": RoomAlreadyExistsError,
    "room_missing": RoomNotFoundError,
    "participant_exists": ParticipantExistsError,
    "participant_missing": ParticipantNotFoundError,
    "identity_missing": IdentityNotFoundError,
    "address_linked": AddressLinkedError,
    "event_missing": EventNotFoundError,
    "task_missing": TaskNotFoundError,
    "key_taken": IdempotencyKeyTakenError,
    "index_taken": EventIndexTakenError,
    "value": ValueError,
    "unsupported": NotImplementedError,
    "overflow": OverflowError,
    "integrity": IntegrityError,
    "schema": SQLiteSchemaError,
    "postgres_schema": PostgresSchemaError,
    "unavailable": RuntimeError,
}
