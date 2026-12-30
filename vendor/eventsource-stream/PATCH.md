# eventsource-stream 0.2.3

Copied from the [published crate](https://crates.io/crates/eventsource-stream/0.2.3)
at upstream commit `3d46f1c758f9ee4681e9da0427556d24c53f9c01`.
The archive SHA-256 is
`74fef4569247a5f429d9156b9d0a2599914385dd189c539334c625d8099d90ab`.
The original README and manifest declare MIT OR Apache-2.0. The manifest
disables publication and omits dependencies used only by the upstream
examples and integration tests.

For [RUSTSEC-2026-0733](https://rustsec.org/advisories/RUSTSEC-2026-0733.html)
the first nonempty chunk uses `strip_prefix` to consume one whole UTF-8
byte order mark. The parser also spells out its borrowed line lifetimes and names the
ignored comment text so it builds with warnings denied.
The regression test runs in the provider workspace with
`cargo test -p roomkit-providers-uzu --test eventsource`.

When a fixed version compatible with Uzu is published, remove this
directory and the patches in both Cargo manifests. Update both lock
files, refresh the native notices and run the regression test and audits.
