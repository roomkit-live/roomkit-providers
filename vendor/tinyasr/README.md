# tinyasr

The speech recognition library of [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr),
copied at commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` under the
[Apache License 2.0](LICENSE).

It is copied rather than named as a dependency for two reasons.

- Version 0.1.0 on crates.io predates the change of license and is GPL-3.0-or-later.
- The repository holds the weights of every language in its history. Cargo would
  fetch about 2 GB to build it from a Git revision.

`src` and `include` are unmodified. `Cargo.toml` builds the Rust library alone,
leaves the profile to the workspace and turns off its lints for this copy.
`rustfmt.toml` keeps `cargo fmt` away from it. Replace this directory with the crates.io
dependency once a release carries the Apache license.
