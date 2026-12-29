"""PostgreSQL DDL schema for the relational ConversationStore.

Owns the DDL used by ``PostgresStore``. Two concerns are kept strictly
separate:

* ``SCHEMA`` — **additive, idempotent** schema setup (``CREATE TABLE IF NOT
  EXISTS``, index touch-ups, bounded repairs for newly added columns, and
  one-time rewrites a rule change needs, each recorded in ``schema_version``
  so it runs once). Safe to run on every connect; never drops a table. Its one
  deletion of rows is that of address rows a rewrite finds stale (version 5), once.
  This is the only schema batch ``PostgresStore.init()`` executes.
* ``V1_TO_V2_DROP`` — the **destructive** v1→v2 migration. It drops every
  table (data loss) and is *never* run automatically. It is applied only by
  the explicit, opt-in ``PostgresStore.migrate()`` after the caller confirms
  a backup.

Keeping the destructive DDL out of the connect path means a routine
``init()`` — e.g. after a library upgrade — can never delete a user's data.
"""

from __future__ import annotations

from roomkit_providers.store._postgres import _schema

SCHEMA, SCHEMA_VERSION = _schema()
"""The table layout's generation, which ``migrate()`` reports. The rows of
``schema_version`` above 2 record one-time data rewrites, not a new layout."""

# Tables owned by RoomKit, in dependency order (children before parents) so a
# CASCADE-free reading of the list still makes sense. Used to build the
# destructive migration DDL and to report what a migration would drop.
V1_TABLES = [
    "read_markers",
    "observations",
    "tasks",
    "identity_addresses",
    "identities",
    "participants",
    "bindings",
    "event_sequences",
    "events",
    "rooms",
    "schema_version",
]

# Detects the v1 (JSONB-blob) schema by the presence of the ``data``
# column on the ``rooms`` table of the schema this session writes to: a
# namesake in another schema is another deployment's. Returns a single
# boolean.
V1_DETECT = """\
SELECT EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_schema = current_schema()
      AND table_name = 'rooms' AND column_name = 'data'
)
"""

# DESTRUCTIVE: drops all v1 tables. Applied only by PostgresStore.migrate()
# with explicit confirmation — never by init(). ``schema_version`` is dropped
# last so a partial failure still reads as "not yet migrated". Each table is
# the one of the schema this session writes to: through search_path, a table
# the v1 schema lacks would be another deployment's.
V1_TO_V2_DROP = "\n".join(
    "DO $$ BEGIN EXECUTE format('DROP TABLE IF EXISTS %I.%I CASCADE', current_schema(),"
    f" '{t}'); END $$;"
    for t in V1_TABLES
)
