# Contributing

Start with the [project overview](README.md). Keep public behavior, examples
and documentation consistent with the implementation, and keep what exists
distinct from what is planned.

## Running examples from a checkout

Clone [roomkit-examples](https://github.com/roomkit-live/roomkit-examples) alongside this repository.
For a different location, set `ROOMKIT_EXAMPLES_DIR` to the absolute path of
that checkout. The Python installation tests run the examples against each
built artifact. With Python 3.11+ and Rust 1.94.1+, `make examples` builds the
scripted Rust examples against the local crates in a temporary package.
The [example index](examples/README.md) lists the available programs.

## Development environment

Rustup selects the toolchain pinned in `rust-toolchain.toml`; the workspace defaults to Rust 1.94.1. The WhatsApp Personal SDK requires Rust 1.95. The Python binding requires 1.95 on Linux and 1.98 on Apple Silicon for Uzu. On Linux, [LiveKit WebRTC](crates/roomkit-providers-livekit/README.md#check-admission-offline) requires pkg-config and GLib development headers. Checks that enable all features also build [Uzu with Vulkan](crates/roomkit-providers-uzu/README.md#linux-with-vulkan) and need its shader toolchain.
The [FFmpeg video stages](crates/roomkit-providers-ffmpeg/README.md) need
pkg-config, Clang and the development headers for libavcodec, libavformat,
libavutil, libswscale and libswresample. The codec tests use a build with libx264 and AAC.

The embedded [transcribe.cpp recognizer](crates/roomkit-providers-transcribe-cpp/README.md)
needs CMake and a C++ compiler. Linux checks with all features also require
Vulkan development files, `glslc` and SPIR-V headers (on Ubuntu,
`apt install libvulkan-dev glslc spirv-headers`).
Install cargo-deny for dependency checks:

```sh
cargo install cargo-deny --locked
make hooks
```

`make hooks` enables the optional commit-message hook.

The Python package also needs CPython 3.12 or newer and
[uv](https://docs.astral.sh/uv/), which runs maturin and ruff at a version
within the range the `Makefile` names. Name a local installation in their
place, for instance one in a virtual environment of the repository (`.venv`
is ignored by git):

```sh
uv venv --python 3.12 .venv
uv pip install --python .venv/bin/python 'maturin>=1.15,<2' 'ruff>=0.14,<1'
make python-check PYTHON=.venv/bin/python MATURIN=$PWD/.venv/bin/maturin RUFF=$PWD/.venv/bin/ruff
```

The checks install the version of RoomKit present in `PYTHON`'s environment.
To reproduce the CI checks, install the same release.

```sh
uv pip install --python .venv/bin/python roomkit==0.123.0
```

## Testing the Python PostgreSQL providers

The offline suite checks construction and invalid options. To run the live
store contract, advisory lock and full-text search tests, install the local
provider wheel, a RoomKit SDK with `roomkit.store.written` and
`roomkit.track_host_room_lock`, and asyncpg for cross-driver checks. Set
`ROOMKIT_TEST_POSTGRES_DSN` to a disposable test database on `127.0.0.1` or
`::1`. The test user needs permission to create schemas. Tests that
write data create a private schema and drop it afterwards. Lock tests check
contention with the reference driver, cancellation and shutdown.

```sh
python -m unittest discover -s tests/python -p test_postgres_store.py -v
```

## Validation gates

| Command | Scope |
| --- | --- |
| `make fmt` | Format the workspace |
| `make all` | Formatting, Clippy, the check of `scripts/no-network.sh`, tests, the examples, rustdoc and dependency policy |
| `make msrv-toolchain msrv` | Install and check the minimum Rust toolchain |
| `make redis-test` | The turn backend on Redis, on the Redis server `REDIS_URL` names: its functional tests, its interop with RoomKit's Python and its example |
| `make python-check` | The Python package: the binding's formatting, Clippy, rustdoc and dependency policy, the Python lint, then a wheel and a source distribution, each installed beside the RoomKit of `PYTHON`'s environment and tested |
| `make python-msrv` | Check the binding on the minimum Rust toolchain |
| `make python-wheel` | Build the optimized wheel into `dist/` |
| `make api-snapshot` | Rewrite the snapshot of the Python public API from a freshly built wheel |

Run relevant checks during development, then `make all`. Run the MSRV check
after adding dependencies or using newer standard-library APIs. For a change
to the Python package, the binding or what they are built from, also run
`make python-check`, and `make python-msrv` after a change of dependencies.

`make all` needs no Python interpreter: the binding is a workspace of its
own (`bindings/python`), which the Rust workspace does not build.

With populated Cargo caches and an advisory database, an offline check can use
`CARGO_NET_OFFLINE=true make DENY_FLAGS=--offline all`. This checks cached
advisories only; CI refreshes them. Required checkers must not be silently
skipped.

## Contracts and tests

Test observable behavior: what a caller reads and what goes on the wire,
especially boundaries, failures, cancellation and cleanup.

- No test reaches a vendor's service. A provider is tested against a local
  fake of the wire it speaks.
- An example runs with no service and no key: it starts the servers it
  talks to on local ports, checks what it shows and fails otherwise. `make
  all` runs the scripted scenarios through `make examples`.
- A provider reads the proxies and the certificate authorities of its
  environment when it is built, and the crates forbid unsafe code (but for
  the C calls of `crates/roomkit-providers-neutts/src/ffi.rs`), so no test
  sets a variable of its own process. A test of what a provider reads
  there runs a child in the environment it gives it
  (`crates/roomkit-providers-client/tests/environment.rs`, the example
  `behind_a_proxy`); a Python test sets `os.environ` before it builds its
  provider. Any other test gives its client what an environment would name,
  and `scripts/no-network.sh` drops those variables of the machine, so that
  a developer's proxy changes no test. A provider a test points at a fake
  goes there directly, whatever proxy the environment names
  (`Client::pointed_at`, which a provider's `point_at` calls): a test names
  its endpoint through `point_at`, never by a base URL alone.
- A certificate a test needs is signed by an authority the test makes when
  it runs: with `rcgen` in Rust, with the `openssl` program in Python, whose
  tests are skipped, saying so, where the machine has none. No key is
  committed.
- A test does not wait on a timeout, and asserts nothing about how fast an
  answer comes. It waits on what the local fake observed, then lets the
  timeout's time pass at once (the tests' `let_pass`).
- No key belongs in a fixture, a test or a command. Default checks require no
  external service and no credentials.
- The turn backend on Redis (`roomkit-providers-redis`) is proven on a Redis
  server: its functional tests, its interop with RoomKit's Python and its
  example of two processes. Without `REDIS_URL` they skip themselves, saying
  so, and `make all` runs none of them: no server is reachable from the
  namespace its tests run in. `make redis-test` runs them on the local
  server `REDIS_URL` names, outside that namespace; it is the one target
  that does. The interop needs `ROOMKIT_PYTHON` too, the interpreter of a
  RoomKit checkout installed editable with its Redis extra.
- No test asks a name of the network. A test of `validate_public_url` gives
  its own answers for the names it resolves, or uses a URL that needs none.
- A bug fix brings the test that failed before it.

## One public API

The project is meant to be used from Rust and from Python, and by RoomKit in
both. It has one public API: the same names, parameters, defaults and
behavior everywhere, apart from what a language forces, such as Rust's casing
of an acronym, a struct of named fields for keyword arguments or a `Result`
for a raised exception.

- A type that RoomKit's Python API already names keeps that name here.
- Any other difference needs a maintainer's decision before it is written.

## What a provider is

What a provider is belongs to RoomKit's core: the request it is asked, the
answer and the events it gives, its failure, the trait it implements. This
repository holds the providers of vendors and defines none of that. A
provider crate takes it from RoomKit's Rust core (`roomkit-ai`, `roomkit`,
`roomkit-core`), at the revision the workspace's `Cargo.toml` names, which
is the one a host pins: a build holds one of each of these crates.

- Something the core lacks or decides wrongly is fixed in the core, not
  copied here.
- The core gives its types no JSON form. What crosses to Python, and what a
  recorded case holds of a request and its result, is JSON in the form of
  RoomKit's Python models (`model_dump(mode="json")`): that conversion, and
  nothing else, is `bindings/python-forms`. The replay of the recorded
  cases reads every request and every result through it and requires that
  each writes back unchanged.

## Fixtures written by RoomKit's Python

A crate that decides something as RoomKit's Python decides it is held to a
fixture Python wrote. `make all` and CI only read a fixture: they need no
Python. A fixture records the RoomKit version it was written from.

A capture runs in an environment pinned next to the scripts, not in
RoomKit's lock: the captures that share one have their file,
`scripts/<family>_capture_requirements.txt`, which holds every distribution
at one version and the Python, and whose comment says how to build it. A
script names its file (`PINS_FILE`), refuses any other interpreter
(`scripts/capture_pins.py`) and writes the pins in its fixtures' header.
The versions the fixtures record are pinned as recorded: a pin moves with
the fixtures it changes, recaptured in the same commit.

`roomkit-providers-client` is checked for the proxies it reads from the
environment: `make python-proxy-cases` rewrites
`crates/roomkit-providers-client/tests/fixtures/python_proxy_cases.json`,
which proxy the client of RoomKit's Python providers takes for each endpoint
of a table of environments, with the user and the password it gives that
proxy, or the exception it raises when it is built.
`PYTHON` needs RoomKit's `openai` extra; the script builds clients and sends
nothing. A case the crate decides otherwise is named in the test, with the
reason.

`roomkit-providers-http` is checked the same way: `make python-public-urls`
rewrites `crates/roomkit-providers-http/tests/fixtures/python_public_urls.json`,
what RoomKit's Python `validate_public_url` decides of a table of URLs and
addresses, with the same `PYTHON`. The script answers its own lookups from a
table the fixture carries, and the test resolves from that table. A case
where the crate does not decide as Python is named in the test, with the
reason, never left out of the fixture. The fixture also carries the
characters that Python's Unicode data turns into a delimiter of a URL, which
the crate lists: the same command writes the notice of that data as
`crates/roomkit-providers-http/LICENSE-UNICODE`, and the crate is
`MIT AND Unicode-3.0`.

`roomkit-providers-openai` has two fixtures and a catalogue, written with
the same `PYTHON`, which needs RoomKit's `openai` extra for the second:

```sh
make python-openai-config
make python-openai-chat-cases
make python-openai-catalogue
```

The catalogue (`catalog/models.json`) is OpenAI's models as RoomKit's Python
lists them: the provider reads from it what OpenAI's own endpoint takes of a
model. A wire case names the catalogue facts it rests on, and the replay
fails when the catalogue of the crate says otherwise.

- `python_config_forms.json` holds the JSON forms of Python's `OpenAIConfig`:
  what it dumps of a table of keyword arguments, the inputs it refuses, the
  inputs it converts, which `OpenAiConfig` refuses, and whether each of a
  table of base URLs is OpenAI's own endpoint.
- `python_chat_cases.json` holds the wire cases: for each, a configuration,
  a request, the HTTP requests Python's `OpenAIAIProvider` sent to a fake of
  the endpoint with what the fake answered, and what Python returned, of a
  completion asked whole or streamed, or of the model listing. The
  cases are listed in `scripts/openai_chat_cases.py`, each with the kinds of
  behaviour it shows; the `python_chat_cases` test requires every kind, so a
  case is added there with its kind, and a kind is never dropped. Nothing
  that changes from a run to the next is recorded. The script:
  - removes every `OPENAI_*` variable of the environment, which the SDK
    reads its key and its base URL from when a client is given none;
  - stops the SDK's clock, at the instant the fixture names;
  - counts the ids Python mints instead of drawing them;
  - takes none of the SDK's waits, and records each;
  - leaves out the headers of the SDK and of the platform. The replay
    requires the provider's own `User-Agent` in their place, unless the
    case's configuration names one.

  It must write the same bytes twice. The fixture names the commit of
  RoomKit it ran against and whether its files were clean, when RoomKit was
  imported from its own checkout, and, on a case that calls OpenAI's own
  endpoint, what the provider read of the model's catalogue entry. It is
  written with an indent of one: one member per line, for a diff to read.
- A case says how a replay takes it. Where the openai SDK decides a
  behaviour, not RoomKit, the case says so under `sdk`: the Rust provider
  has no SDK under it. A case that fails says under `compare` what a replay
  reproduces of the failure, and whose words its message holds: RoomKit's
  and the server's are compared, the SDK's and Python's are not. The test
  derives that label again from the failure and from what the fake sent. A
  case that pins a behaviour of Python that is not settled says so under
  `questioned`: a possible defect reported upstream (`POSSIBLE_DEFECTS` of
  the cases' module), or a point where the Rust provider is planned
  otherwise and the maintainer decides (`TO_DECIDE`). The test lists both:
  a case joins or leaves the module's table and the test's with the
  decision.
- A stream's body is a list of reads, each any bytes: a read that is UTF-8
  is written as its text, any other in hexadecimal.
- The provider replays every case (`src/replay`), its fake serving a stream
  in the reads the case records, which the replay checks. A case the
  provider answers otherwise than Python is never skipped: it is named
  there, in the list its case belongs to (questioned in the fixture, a
  failure no provider reproduces, or a rule of the provider's own), with
  the reason, the differences from Python its replay shows, and what the
  provider does instead. Both are asserted: a named case that differs
  otherwise than its entry states fails as one that does otherwise.

`roomkit-providers-anthropic` has the same three, written the same way,
the second with RoomKit's `anthropic` extra:

```sh
make python-anthropic-config
make python-anthropic-messages-cases
make python-anthropic-catalogue
```

What is said above of the OpenAI fixtures holds for them:
`python_config_forms.json`, `python_messages_cases.json` with its cases in
`scripts/anthropic_messages_cases.py`, and `catalog/models.json`. What the
two capture scripts share is written once, in `scripts/wire_capture.py`:
what a case is, how the fake answers, how an exchange, an outcome and a
failure are written, and how the fixture is put together. A script adds what
its provider and its SDK decide:

- **where the fake sits**, chosen to change the least of what the provider
  does. Python's OpenAI provider is given a transport. Its Anthropic
  provider takes none, and builds a client of its SDK for each key: there
  the fake replaces, for the time of a call, the one method the HTTP
  library sends a request with, so the provider and the SDK build every
  client as against the real endpoint;
- **what would change from a run to the next**, stopped, counted or
  recorded off the path of a request: the SDK's clock, its waits, the ids
  Python mints;
- **the headers of the SDK and of the platform**, which are left out, and
  whose words a failure's message holds.

A case may carry `before`, the calls made on the same provider before its
own, for a behaviour that depends on them: the key of one request, which
must not be left to the next.

## Maintaining the llama.cpp build

Run `make update-llamacpp` for the latest stable release or
`make update-llamacpp BUILD=b13368` for a numbered build. A stable release
tag such as `BUILD=v1.1.1` resolves through its `nightly-tag.txt`. Review
`crates/roomkit-providers-llamacpp/src/builds.json` and test the new build
before committing. If the release lacks an archive for a supported platform,
the command leaves the manifest unchanged. Pick a build with all the
required archives. Upstream shipped its last Intel Mac archive in b13171, so
`macos-x64` stays on the build listed under `held` in the manifest.
The Glimmer build stays pinned independently.
`make test-llamacpp-build` checks archive selection and digest validation
offline.

The Python comparison uses the independent SDK implementation recorded in
`crates/roomkit-providers-llamacpp/tests/fixtures/python.json`. Check out
its `roomkit_commit` in a clean worktree and use the environment described
in `scripts/openai_capture_requirements.txt` with that worktree installed
in editable mode. Run `make python-llamacpp-cases PYTHON=/path/to/venv/bin/python`.
The capture writes only the reference requests and server arguments.
Current RoomKit calls the native implementation under test.

## The Python package

`python/roomkit_providers` is RoomKit's: a provider there is a RoomKit
`AIProvider`, and the package depends on RoomKit. It wraps the native module
`roomkit_providers._native` (`bindings/python`), which holds no behaviour of
its own: what a provider sends and reads stays in the provider crates.

- **Written once for every provider.** What translates between RoomKit and
  the contract belongs to no vendor: `python/roomkit_providers/llm/_provider.py`
  (a context to the contract's request, an answer to RoomKit's models, a
  failure to RoomKit's exception, the first-token metric, and how a
  provider is built from its configuration), `llm/_config.py` (what every
  configuration does), `llm/_tokens.py` (a host's source of bearer tokens,
  answered on the loop of each call) and, in the binding, the one class
  that holds any provider of the contract as its object-safe form,
  `DynAiProvider` (`src/provider.rs`, with `src/stream.rs`,
  `src/runtime.rs`, `src/fork.rs`, `src/errors.rs` and `src/tokens.rs`),
  and the entries Python calls for any vendor (`src/vendor.rs`). A provider's own part is the members of its
  configuration, one class statement, and one `impl Vendor` in the binding.
  Adding a provider must change none of the shared files:
  `tests/python/test_generic.py` lists them and fails when one of them
  holds a vendor's name or reads the name of a class.
- Named configuration presets are class methods that return the same
  configuration with keyword arguments. Optional session operations belong
  to a shared subclass such as `InteractiveProvider`. The vendor selects
  that subclass and inherits the guarded session methods.
- Speech configurations may use frozen, strict Pydantic models for nested
  settings. Keep derived properties read-only. Use private JSON serializers
  for binary values. The shared provider handles all native calls, including
  audio transfer. The structural tests check these boundaries and reject
  imports of transport clients in vendor modules.
- A standalone client such as the Fish turn detector or ElevenLabs media
  client has no corresponding RoomKit provider factory. Pair its Python
  module with its native entry in `STANDALONE_CLIENTS` in
  `tests/python/test_generic.py`. These entries must check for a fork and
  take their settings from the caller. Test their operations separately.
- **What guards a provider is written once too**, so that no provider can
  leave it out: a configuration held where no frame shows it while a
  provider is built, and a `repr` that shows no secret; the key opened in
  native code; the refusal of a forked child before every entry into the
  native module; a failure of the native module raised as RoomKit's
  exception; a panic in any entry, one that does not wait included, made
  the provider's failure (`guarded`, in `src/errors.rs`); the key a host
  lends one request removed from every failure of that request.
- **One rule records the first token**, in `llm/_provider.py`: a stream at
  its first text or reasoning that is not empty, a whole answer when it
  came, if it holds text or reasoning. No provider has a rule of its own.
- **What crosses is JSON text**, both ways, in the contract's forms: a
  request as one text, a whole answer as one text, a stream as the list of
  every item already received at each crossing. A stream is read on the
  bridge between two crossings, at most 64 items ahead of what Python took,
  and a crossing never waits to gather more. A failure crosses as its
  attributes, and a request the contract refuses is one, of before the
  request. A context's metadata does not cross. A key never crosses
  inside a JSON text: a configuration's, and the one a host lends one
  request, each cross apart, and the second is put back into the request in
  Rust, where a provider reads it.
- **Every call that waits returns an awaitable.** It is stopped by dropping
  its future: when its task is cancelled, when its stream is closed, and
  when the interpreter exits. A panic of its work is a failure of the call.
- **One thread takes the interpreter's lock** (`src/runtime.rs`): the one
  that hands the end of each call to Python, every call that ended while it
  waited for the lock under one hold of it. A panic while a call is handed
  fails that call and no other. Should the thread end, a call made
  afterwards is refused at once, and a call under way is handed by the
  thread that ran it. The four workers that run the
  calls hold no Python reference they could drop without the lock, and what
  a call fails with is made an exception under it. PyO3 otherwise keeps the
  references to release behind a lock of its own, which every entry into
  the module takes, and which a forked child could find held for good. Keep
  it so: no `Py<...>` in what a worker owns, no `PyErr` built off the lock.
- **A forked child never enters the native module.** The package refuses it
  in Python (`python/roomkit_providers/_process.py`), which every path into
  the native module goes through first. What an object the child inherited
  holds of the bridge is left as it is, not released (`Kept`, in
  `src/fork.rs`). `benchmarks/fork_children.py` forks children under load
  and counts those that hang.
- **The tests** (`tests/python`, `unittest`) run against the installed
  package. `scripts/check-python.py` builds a wheel and a source
  distribution, checks what each contains, installs each in a new
  environment beside the RoomKit of `PYTHON`'s environment
  (`scripts/roomkit_env.py` names it: where it was installed from, else its
  version), and runs the tests and the examples on both. A test waits on
  what the other side observed, never on a timer.
- **The shared part is tested with no vendor and no HTTP**
  (`tests/python/test_provider.py`), against a scripted provider: the
  contract's `MockAiProvider`, which the binding builds under its `testing`
  feature (`src/testing.rs`). It is also a vendor of no vendor, so that the
  entries every vendor gets, and the two classes a provider's module
  derives from, are tested with none. The same feature lets a test make the
  bridge fail on purpose: a panic while a call is handed to Python, the end
  of the thread that hands them. The wheel `scripts/check-python.py` builds
  carries it; a wheel that is distributed, and the source distribution, do
  not, which the check verifies, and those tests are skipped there, saying
  so.
- **A provider is tested against a local fake of its endpoint**
  (`tests/python/fake_endpoint.py`, with each provider's answers in
  `fake_<vendor>.py`), through its public class. The recorded wire cases of
  each provider are replayed through its class (`tests/python/test_replay.py`
  for `OpenAI`, `test_replay_<vendor>.py` for the others), on one harness
  that names no vendor (`replay_cases.py`), which compares as the Rust
  replay does. The cases a provider answers otherwise than Python are read
  from its crate's `tests/fixtures/named_cases.json`, which
  the Rust replay writes from its own list: after a change to
  `src/replay/named.rs`, run `make named-cases` and commit the file; a test
  of the crate fails while the two differ. The replay drives a provider
  through a seam of its crate, its `replay` feature, which sends to a
  loopback address only, sets the clock a `retry-after` date is read against
  and keeps the waits between two tries instead of taking them. The seam is
  one private function of the native module for every vendor, for this
  replay, never for a host. The cases whose fake stops answering under way
  stay with the Rust replay, which moves its own clock. The same test file
  holds the replay to each comparison it makes: one thing of a replayed
  case is made wrong, and the replay must say so.
- **The public API snapshot.** `tests/python/public_api_names.json` and
  `public_api_signatures.json` hold every public name and each signature. A
  test fails while they differ from the code, a compatible addition
  included: the commit that changes the Python surface rewrites them with
  `make api-snapshot`.
- **RoomKit's range** in `pyproject.toml` is the RoomKit the package was
  tested against: widen it with a run of `make python-check` on the version
  added.
- **Licenses.** The wheel ships the notices of every crate its extension
  links (`python/roomkit_providers/licenses/native_dependencies.txt`).
  After a change of dependencies, regenerate them with
  `python scripts/native-notices.py write`; the check fails for a crate
  with no notice. A crate published without its license file gets a copy
  of its upstream's under `bindings/python/licenses/upstream`.
- **What a distribution contains** is the repository's files and what the
  build generates: a file git ignores must not reach a wheel or a source
  distribution (`scripts/artifact_files.py`).
- **No network.** The Rust tests, the Python tests, the examples and the
  benches run where no network is reachable but loopback
  (`scripts/no-network.sh`, which `make test`, `make examples` and
  `scripts/check-python.py` go through): a test that lost its way to its
  local fake fails there instead of reaching a service. Where the machine
  lets a user make no such namespace, the script runs nothing and fails,
  unless `ROOMKIT_PROVIDERS_ALLOW_NETWORK=1` is set: it then says that the
  network is reachable and runs the command as it is. CI sets no such
  variable: each job that runs tests first lets its runner's user make the
  namespace. `make no-network-test`, which `make all` runs, checks the
  script.
- `benchmarks/crossing.py` measures a turn through the package's provider
  and through RoomKit's own, `benchmarks/footprint.py` the threads and the
  connections a busy provider holds, `benchmarks/fork_children.py` the
  children forked under load that hang. None is a test or a gate.

CI runs `make python-check` on CPython 3.12 and 3.14. A separate job
runs `make msrv-toolchain python-msrv` with CPython 3.12. Each of these
three jobs can be retried independently.
The `Python distributions` workflow builds the Linux x86_64 and
arm64 wheels and the source distribution on demand and checks each on its own
architecture. Each installs
RoomKit 0.123.0 and runs the WhatsApp tests alongside the other providers.
Neither workflow publishes packages.

### Adding a provider

A provider of language models is one crate, one module of the binding and
one module of the package. The names follow its vendor: the Rust type
`OpenAi`, the Python class `OpenAI` with `OpenAIConfig`, no `Provider`
suffix.

A provider that owns an inference process can also expose its local endpoint
and explicit startup through the shared `ManagedServer` mixin. Its binding
supplies the optional lifecycle with `Vendor::managed`. Generate, stream and
close still use the same provider contract. The managed llama.cpp crate
captures its launch and local chat-template settings with
`make python-llamacpp-cases`; its Chat Completions transport is shared with
the existing OpenAI wire replay.

In Rust, in this order:

- **The wire cases first**, captured on RoomKit's Python provider before
  any Rust is written: `scripts/<vendor>_<api>_cases.py`, the table of
  cases, and `scripts/generate_<vendor>_<api>_cases.py`, which runs them
  on `scripts/wire_capture.py` and writes the crate's fixture
  ([JSON forms](#json-forms)). With them, the scripts of its configuration's
  forms and of its catalogue, and a `make` target for each. A case that pins
  a behaviour of Python that is not settled is marked `questioned`, and
  every one of them is decided before the provider is reviewed: followed, or
  named in the replay with its reason.
- `crates/roomkit-providers-<vendor>`: the provider, which implements the
  contract's `AiProvider`, and its configuration, the JSON form of Python's.
  A directory under `crates/` is a member of the workspace by itself: the
  workspace's `Cargo.toml` changes only for a dependency the crate brings.
  It holds its wire and nothing else: how a request is written, how an
  answer and its events are read, how an error body is read, its
  catalogue. The HTTP client, the proxies and the certificate authorities
  it reads from the environment, the tries of a request, the bounds of an
  answer, the base URLs refused when a provider is built and the exit of
  its failures are `roomkit-providers-client`'s, whose README says how a
  provider is written on it. The provider reads the key of one request
  through the contract's `request_api_key`, the failure of a generation
  leaves with its request (`Exit::leave_for`, `stream::leaving`), and
  nothing is read from the environment. Its exit is the one its client
  makes (`Client::exit`), and a provider that cannot be built leaves
  through `Exit::unbuilt`. A header of its configuration is made with
  `configured_header`, so that no `Debug` form shows its value. A vendor's
  name that Clippy would take for an identifier joins `doc-valid-idents` in
  `clippy.toml`.
- **Its tests**, on the harness of `roomkit-providers-client` (its `harness`
  feature, a dev-dependency): the replay of every case of the fixture
  through `Replays` (`src/replay/`), the cases it answers otherwise named
  with their reason (`src/replay/named.rs`), the replay's self-test with
  the wrongs of its own wire, and the fixture held to its shape
  (`tests/python_<api>_cases.rs`, on `harness::shape`). Both counts of the
  replay are asserted. Then what no recorded case shows: a stream dropped
  or a call cancelled under way, a stream that stalls, the bounds, the key
  of one request. The replay itself holds the key of one request out of
  every failure, with nothing to write (`Replays::key_refused` where the
  wire words a refusal otherwise). `harness::exit` is the exit of a test
  that has no client; `Client::set_pace` and `Client::set_stream_limit` are
  there under the `harness` feature alone.
- **Its `replay` feature**, which forwards to the client's, for the replay
  the Python tests run through the binding; a line of `make named-cases`
  for its `tests/fixtures/named_cases.json`.
- **An example** against a local server it starts itself. Register the example
  in [the Providers manifest](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/Cargo.toml) and add its name
  to [the scripted checks](https://github.com/roomkit-live/roomkit-examples/blob/main/scripts/check_integrations.py).
- **Both lock files**: `Cargo.lock`, which cargo rewrites for the new
  crate, and `bindings/python/Cargo.lock` once the binding depends on it.
- What the provider needs that another has or would need is not copied: it
  moves to `roomkit-providers-client`, or to the contract when it is a
  rule of RoomKit's and no wire (`fence` and `identifier`, for a text from
  outside a wire has no place for). How a catalogue and the page of a
  listing are read is the client's `catalogue`; a provider keeps its tags
  and what it does of each. Such a move is a change to what every
  provider shares, made and reviewed apart from the provider.
- **Its name and its label.** The contract's defaults are not a
  provider's: `name()` answers the Rust type's name and `label()` nothing.
  The provider answers `name()` with the class name of RoomKit's own
  provider (`OpenAIAIProvider`), which is what RoomKit records an answer
  under, and `label()` with what its failures carry as their provider
  (`openai`). The binding refuses to build a provider that answers either
  otherwise.

In the binding, a workspace of its own:

- `bindings/python/src/vendors/<vendor>.rs`: one `impl Vendor`
  (`src/vendor.rs`) and nothing Python calls: the provider's and the
  configuration's types; `NAME`, the module's name; `RECORDED_AS` and
  `LABEL`, what the provider must answer as its name and its label;
  `keyed`, which puts the key into a configuration, and says what no key
  means for a provider whose key is optional; `built`; and `replaying`, the
  provider's replay seam. Every entry Python calls for a
  vendor is written once, in `src/vendor.rs`, with what guards it: the key
  opened in native code, a panic made the provider's failure, the name and
  the label checked.
- **The configuration's type** (`Vendor::Config`) is the crate's own where
  the crate reads what Python's configuration holds as it is
  (`vendors/openai.rs`). It is a wrapper type of the module where Python's
  configuration keeps a value already transformed, as RoomKit's does, and
  the crate's configuration would transform it again as it reads it: the
  wrapper reads the crate's configuration and puts that value back in the
  form the crate transforms into what Python kept. `Kept`, in
  `vendors/anthropic.rs`, does it for a base URL, which both sides keep
  without the path of the API it ended with: a URL that named the path
  twice would otherwise lose it twice. The wrapper is the module's own;
  the shared part reads a configuration through it and does not change.
- `bindings/python/src/vendors/mod.rs`: the module's line, and its line in
  `VENDORS`.
- `bindings/python/Cargo.toml`: the crate, with its `replay` feature; then
  `bindings/python/Cargo.lock`, which cargo rewrites, and
  `python scripts/native-notices.py write` for the notices of what the
  crate brings (`python/roomkit_providers/licenses/native_dependencies.txt`,
  and the wheel's license in `pyproject.toml` when a license is new).

In Python:

- `python/roomkit_providers/llm/<vendor>.py`: two class statements and a
  docstring each, exported by its `__all__`.
  - The configuration derives from `Config` (`llm/_config.py`) and states
    its members, with the defaults and the checks of RoomKit's
    configuration: its key among them, `api_key`, a `SecretStr`, optional
    where RoomKit's is, and no such member for a provider that takes no
    key. Its class statement names the vendor as the binding
    does, RoomKit's configuration it stands for, and the switches the
    provider decides from the model:
    `class OpenAIConfig(Config, vendor="openai", stands_for=..., decided=(...))`.
  - The provider derives from `Provider` (`llm/_provider.py`) and names its
    configuration: `class OpenAI(Provider[...], config=OpenAIConfig)`. It
    writes no `__init__`.

  The module imports neither the native module nor `_process`, and defines
  none of what every provider gets from the two classes: how a provider is
  built, the veil that keeps a configuration out of a traceback's frames,
  the `repr` that shows no secret, the refusal of a forked child, a failure
  raised as RoomKit's exception. It imports names and no module whole: the
  two shared classes, names of `typing` and of pydantic, RoomKit's
  configuration. Its classes have no other base, and no member or rule
  named as something the shared class defines. The module of the binding
  reads no environment. `tests/python/test_generic.py` fails for a vendor's
  module that does otherwise, and says in its docstring what no search of
  the kind can find.
- `tests/python/test_<vendor>.py`: the provider through its public class,
  against a local fake of its endpoint, with what writes its answers in
  `tests/python/fake_<vendor>.py`.
- `tests/python/test_replay_<vendor>.py`: the replay of its recorded cases
  through the package. It states what is the provider's own for the
  harness (`replay_cases.Replays`: its vendor, its classes, its fixture, the
  header its key goes in), its counts, the cases whose fake goes silent,
  which the harness gives a short timeout, and the wrongs that hold the
  harness to what its cases alone show. Every case of the fixture is
  replayed. The harness itself is not edited.
- An example beside the others, with its line in `scripts/check-python.py`.
- `make api-snapshot`, which rewrites `tests/python/public_api_names.json`
  and `public_api_signatures.json` for the two new names.

`python/roomkit_providers/_native.pyi` does not change: a provider adds no
entry to the native module.

Then the README's and the guide's tables, and a line of the changelog.
Nothing else: a provider that needs a change to the contract, to
`llm/_provider.py`, `llm/_config.py`, `llm/_failure.py`, `_process.py` or to
the binding's modules outside `vendors/` is a change to what every provider
shares, made and reviewed as one. `tests/python/test_generic.py` lists the
shared files and holds them to it: none names a vendor, however the name is
written, and none reads the name of a class.

## Implementation boundaries

- A provider crate holds its vendor's wire and nothing of what a provider
  is: that is the core's.
- Put dependency versions in `workspace.dependencies`; consuming crates enable
  only the features they need.
- The host sets endpoints, credentials, timeouts and limits explicitly. A
  provider reads no environment variable and no global state for them.
- A credential appears in no log, no debug representation and no result,
  and an error's text carries none of 8 characters or more that a server
  sent back, as it is or as the code that builds the error writes it again
  (as JSON, as a quoted value); a provider's README states what it cannot
  recognise.
- Document public items; return typed failures instead of panicking on what a
  caller or a service sends.
- Prefer `#[expect(lint, reason = "...")]` for a justified lint exception.

## Documentation

Code, comments, examples and public documentation use English and generic
data. Keep local files out of version control with your checkout's
`.git/info/exclude` and do not force-add ignored material.

## Commits

Use `type(scope): summary`, at most 72 characters, for example
`feat(llm): add the request contract`. The hook and CI share the same
checker. Record user-visible changes under `Unreleased` in
[CHANGELOG.md](CHANGELOG.md).
