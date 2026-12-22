# roomkit-providers-pyroscope

Profile Rust CPU work on Linux or macOS, on x86-64 or ARM64. The Grafana
agent runs in the process. Its pprof backend uses the process profiling
timer and SIGPROF. Run one sampler per process and avoid combining it with
another tool that uses the same timer.

```rust,no_run
use roomkit_providers_pyroscope::{PyroscopeProfiler, PyroscopeProfilerOptions, SessionTags};

fn profile() -> Result<(), roomkit_providers_pyroscope::Error> {
    let mut profiler = PyroscopeProfiler::new(PyroscopeProfilerOptions {
        application_name: "voice".into(),
        server_address: "http://localhost:4040".into(),
        ..Default::default()
    });
    profiler.start()?;
    {
        let _session = profiler.tag_session(SessionTags {
            room_id: Some("support"),
            backend: Some("local"),
            ..Default::default()
        })?;
        // Process a block of audio here, without an await.
    }
    profiler.stop()
}
```

The default server is `http://localhost:4040`, the application name is
`roomkit`, and the default rate is 100 samples per second of CPU time.
Use `tags` for application labels and `tag` for a map of labels scoped to
the calling thread. Nested guards restore the outer labels. Keep the guard
around synchronous work only. An idle session may produce no CPU samples.

For a hosted collector use an HTTPS URL and the separate
`basic_auth_username`, `basic_auth_password` and `tenant_id` options.
Only tag identifiers you intend to send to the collector. Start and stop
outside the audio callback. Stopping waits for the worker to finish its
last upload. With the default ten-second upload interval, shutdown can wait
for the next timer tick in addition to any pending network request. Network
delivery is best effort.

Python applications use [the Python profiler](../../guide/python.md#tracing-and-profiling)
to sample Python stacks. The GIL, on-CPU filter and subprocess options
belong to that sampler.
