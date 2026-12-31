# Storage and shared state

Keep conversations in SQLite or PostgreSQL, and share turns, deliveries and
events between processes with Redis. The drivers are native: none needs
asyncpg or redis-py.

## SQLite conversation storage

The Python adapter runs the Rust SQLite store in process. It requires a
RoomKit SDK that exports `roomkit.store.written`. Other providers still work
with the package's minimum SDK version.

```python
import asyncio

from roomkit.models import Room
from roomkit_providers.store import SQLiteStore


async def main() -> None:
    store = SQLiteStore(":memory:")
    try:
        await store.create_room(Room(id="demo"))
        print(await store.get_room("demo"))
    finally:
        await store.close()


asyncio.run(main())
```

Pass a file path to persist conversations across restarts. Close the previous
store before opening the file with another SQLite driver. The native store
opens schema 14 and upgrades versions 12 and 13 on first use. Back up older
files and migrate them with the SDK's Python store before switching drivers.
Unsupported versions raise `SQLiteSchemaError`.

## PostgreSQL storage, locks and search

Use `roomkit_providers.store.PostgresStore` with an SDK that exports
`roomkit.store.written`. The native provider owns its connection pool.
Pass a PostgreSQL URL or omit it to read the libpq-style `PG*` settings.
The driver and its [connection options](../crates/roomkit-providers-postgres/README.md)
run in process. The provider does not require asyncpg.

```python
import asyncio
import os

from roomkit_providers.store import PostgresStore


async def main() -> None:
    store = PostgresStore(os.environ["DATABASE_URL"])
    try:
        await store.init(min_size=1, max_size=3)
        async with store.connection():
            room = await store.get_room("demo")
            if room:
                print(await store.get_timeline(room.id))
    finally:
        await store.close()


asyncio.run(main())
```

`async with PostgresStore(url) as store` initializes the pool with its
default limits (2 to 10 connections) and closes it on exit. A
`store.connection()` block holds one connection for sequential calls.
Each write commits independently. Use `commit_event` for an atomic write.

Opening a legacy v1 schema raises `PostgresSchemaError`. Inspect it with
`await store.migrate()` on the same store. Back up the database before
any destructive migration. Replacing the v1 tables requires both
`dry_run=False` and `confirm=True`.

## Room locks and full-text search

Use `PostgresAdvisoryLockManager` with an SDK that exports
`roomkit.track_host_room_lock`. It uses the same lock keys as the Python
SDK, so both drivers serialize writes to the same room during migration.
Pass the initialized manager to `RoomKit(lock_manager=locks, store=store)`.
The manager needs its own pool so a held lock never takes the last
connection available to a query. Size its pool for the number of rooms
that can be active at once.

`PostgresKnowledgeSource` ranks documents with PostgreSQL full-text search.
Choose a text search configuration installed on your server. Use a unique
document ID across rooms. Reusing an ID updates the original document.
Pass `room_id` to search only that room. Omitting it searches every room.

```python
import asyncio
import os

from roomkit_providers.knowledge import PostgresKnowledgeSource
from roomkit_providers.store import PostgresAdvisoryLockManager


async def main() -> None:
    url = os.environ["DATABASE_URL"]
    locks = PostgresAdvisoryLockManager(url, max_size=2)
    source = PostgresKnowledgeSource(url, source_name="support", language="english")
    try:
        await locks.init()
        await source.init(min_size=1, max_size=3)
        async with locks.locked("demo"):
            await source.index(
                "Refunds take five days.", {"id": "demo-refunds", "room_id": "demo"}
            )
            for hit in await source.search("refund", room_id="demo"):
                print(hit.content, hit.score)
    finally:
        await source.close()
        await locks.close()


asyncio.run(main())
```

## Moving from asyncpg

Each native provider accepts a URL or `PG*` settings and rejects a
non-null `pool=`. If your application supplies an asyncpg pool, keep
the corresponding SDK import until you can budget for a separate pool.
For example, two pools capped at ten connections each can together use
twenty connections per process.

| Existing import | Native import |
| --- | --- |
| `roomkit.store.PostgresStore` | `roomkit_providers.store.PostgresStore` |
| `roomkit.store.PostgresAdvisoryLockManager` | `roomkit_providers.store.PostgresAdvisoryLockManager` |
| `roomkit.knowledge.PostgresKnowledgeSource` | `roomkit_providers.knowledge.PostgresKnowledgeSource` |

## Redis infrastructure

The native backends open their own connections. Install the Python wheel
and pass a Redis URL to each backend. The default is
`redis://localhost:6379`. Redis Streams delivery needs Redis 6.2 or later.

| SDK import | Native import |
| --- | --- |
| `roomkit.RedisTurnBackend` | `roomkit_providers.turns.RedisTurnBackend` |
| `roomkit.delivery.RedisDeliveryBackend` | `roomkit_providers.delivery.RedisDeliveryBackend` |
| `roomkit.orchestration.RedisStatusBackend` | `roomkit_providers.orchestration.RedisStatusBackend` |
| `roomkit.realtime.RedisRealtimeBackend` | `roomkit_providers.realtime.RedisRealtimeBackend` |

```python
import os

from roomkit import RoomKit
from roomkit.orchestration import StatusBus
from roomkit_providers.delivery import RedisDeliveryBackend
from roomkit_providers.orchestration import RedisStatusBackend
from roomkit_providers.realtime import RedisRealtimeBackend

url = os.environ["REDIS_URL"]
kit = RoomKit(
    delivery_backend=RedisDeliveryBackend(url),
    status_bus=StatusBus(backend=RedisStatusBackend(url)),
    realtime=RedisRealtimeBackend(url),
)
```

Use the kit as an async context manager to stop workers and subscriptions.
For distributed turns, pass `RedisTurnBackend(url)` as `turn_backend` and
configure the same URL, namespace and timeouts on the executors.
Processes sharing a namespace can publish work for each other. Restrict
access to trusted peers.

For an application that shares a `redis.asyncio` client, keep the SDK
import and its Redis extra until you can give the backend its own
connections. The new imports reject a non-null `client=` and identify
the corresponding SDK import. The URL path needs no Python Redis driver.
Keep your existing prefixes and consumer group during migration. Delivery
is at least once. Live status and realtime subscriptions can miss updates
during a disconnect. The shared status history remains available via
`recent()`.
