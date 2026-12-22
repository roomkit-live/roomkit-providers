# roomkit-providers-redis

Distributed turns, delivery queues, status updates and realtime events for
RoomKit. All four backends use the same key names and wire formats as the
Python SDK.

## Distributed turns

RoomKit's core runs an agent's turn in another process than its room's
through a `DistributedTurnBackend`. That backend's logic is the core's; it
reaches the other processes through two ports a service implements:

- a `TurnBroker` carries the messages between processes, an inbox a
  process;
- a `TurnRegistry` keeps what the processes share: their beats, each room's
  holder, the presence last published.

This crate implements both on one Redis server and assembles the backend on
them:

| Name | What it is |
| --- | --- |
| `RedisTurnBackend` | The backend on Redis, as RoomKit's Python `RedisTurnBackend` |
| `RedisTurnBroker` | The broker: a stream per process's inbox |
| `RedisTurnRegistry` | The registry: sorted sets and hashes written by scripts, at the server's time |

## Use

```rust,no_run
use std::sync::Arc;

use roomkit::turns::TurnBackendHandle;
use roomkit::{RoomKit, RoomKitOptions};
use roomkit_providers_redis::{RedisTurnBackend, RedisTurnBackendOptions};

# fn main() -> Result<(), roomkit::RoomKitError> {
let backend = RedisTurnBackend::new(
    Some("redis://localhost:6379"),
    RedisTurnBackendOptions::default(),
)?;
let kit = RoomKit::new(RoomKitOptions {
    turn_backend: Some(TurnBackendHandle::new(Arc::new(backend))),
    ..Default::default()
});
# drop(kit);
# Ok(())
# }
```

The processes given the same server and the same `key_prefix` reach each
other: a room's process submits a turn, the process that serves the agent's
executor runs it. `RedisTurnBackendOptions::client` gives the backend the
application's own connection manager for its commands; the inbox and the
beat keep connections of their own, opened at the URL.

## Delivery, status and realtime

Pass the Redis URL as `Some(url)` or use `None` for localhost. Each backend
has an options struct with the same defaults as the Python SDK.

- `RedisDeliveryBackend` implements `DeliveryBackend`. Redis 6.2 or later
  holds the pending and dead-letter streams and a sorted set of delayed
  retries. A worker renews its leases and can settle only the entries it
  owns. Closing the kit stops the worker. Unfinished entries can be
  claimed after the idle interval. Use idempotent destinations.
- `RedisStatusBackend` stores a capped list and publishes each entry.
  `recent` filters before limiting results. Zero requests the full history.
- `RedisRealtimeBackend` shares a subscription connection across channels
  and uses the core's bounded queue per subscriber. It drops the oldest
  event when a subscriber falls behind.

Both live backends wait for Redis to confirm subscriptions. Readers check
idle connections and resubscribe after a disconnect. Messages published
during that gap can be lost. Calls on an owned command connection report
a response timeout to the caller. The next call opens a new connection.
The backend never replays an ambiguous write automatically.

For operations that need to report connection failures, call the concrete
backend methods returning `Result`. The core's status trait has no error
return. Its adapter logs failures and returns an empty list for an
unavailable history. The realtime trait's infallible subscribe operation
logs the failure and returns an empty ID. Python raises on these failures.

## With RoomKit's Python

The keys, the scripts and the messages are those of RoomKit's Python
`RedisTurnBackend`. A Rust process and a Python process on one server, with
one key prefix, serve each other's turns; the interop test of this crate
holds that.

## What Redis keeps for distributed turns

Every key starts with the backend's `key_prefix` (`roomkit:turns` by
default).

| Key | Kind | Holds |
| --- | --- | --- |
| `inbox:<node>` | stream | The messages posted to a process |
| `alive`, `executors` | sorted set, hash | Each executor's last beat and its declaration |
| `owners` | sorted set | Each room owner's last beat |
| `running:<node>`, `generation:<node>` | set, string | The turns a process runs and the count of its changes |
| `holder:<channel>:<room>` | string | The executor holding a room's state for an agent |
| `presence:<room>:<channel>` | string | The presence last published, kept a week |

A key lasts three heartbeat timeouts past its last write, so a process that
died leaves nothing behind.

## Tests

For the Python bridge, set `ROOMKIT_TEST_REDIS_URL` to an isolated local
Redis instance and run `python -m unittest discover -s tests/python -p test_redis.py`
with the package installed. Each test uses a unique prefix.


The unit tests need no service. The functional tests run on a Redis server
`REDIS_URL` names and skip themselves without it: the contract of the two
ports, as RoomKit's core states it (`roomkit::testing`), the keys and their
lifetimes, a room's turn across two processes, and the interop with
RoomKit's Python.
