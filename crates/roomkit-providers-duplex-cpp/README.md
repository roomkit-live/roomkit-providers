# Local duplex.cpp engine

`DuplexCppEngine` owns one model process and one conversation. Construct a
`Config` with trusted absolute paths to Python, a GGUF model, the shared
library and a DuplexKit checkout. The [local agent](../../poc/duplex-kv/)
lists the tested revisions and dependencies. Model files and third-party
code are supplied by the application.

Rust serializes the commands and owns timeouts, cleanup and playback-prefix
validation. An isolated Python driver calls DuplexKit, which uses the C++
library. Python applications use this same Rust engine through PyO3.

Begin with `Request::Reset`. Send cumulative text with `Preview`, then an
`Answer` or `Cancel`. While speaking, use `Overlap` with an exact split of
the generated response and finish with `EndOverlap`. On interruption, use
`Sync` with the part of the original response confirmed by the transport.
A second sync requires a new answer. An I/O error, timeout or in-flight
cancellation discards the worker. Reset before sending any further input.
Call `close().await` when the session ends.

The native engine has no microphone, audio transport or credentials. The
reference Python provider composes it with the speech providers and the
interruptible channel. The caller controls network isolation and must trust
the local code and assets. The macOS launcher denies network access.
