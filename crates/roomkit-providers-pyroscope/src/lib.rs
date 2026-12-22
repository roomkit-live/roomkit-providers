//! Continuous CPU profiles for Rust applications on Linux and macOS.
//!
//! The profiler samples the process. A tag guard labels only its calling
//! thread. Drop it before yielding to an async executor.
//!
//! ```no_run
//! use roomkit_providers_pyroscope::{PyroscopeProfiler, SessionTags};
//!
//! # fn example() -> Result<(), roomkit_providers_pyroscope::Error> {
//! let mut profiler = PyroscopeProfiler::default();
//! profiler.start()?;
//! {
//!     let _scope = profiler.tag_session(SessionTags {
//!         room_id: Some("support"),
//!         ..Default::default()
//!     })?;
//!     // Process the audio frame on this thread.
//! }
//! profiler.stop()?;
//! # Ok(())
//! # }
//! ```
#![cfg(all(
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

mod tags;

use std::collections::BTreeMap;
use std::fmt;

use pyroscope::backend::{BackendConfig, PprofConfig, pprof_backend};
use pyroscope::pyroscope::{PyroscopeAgent, PyroscopeAgentBuilder, PyroscopeAgentRunning};
use url::Url;

pub use tags::{SessionTags, TagGuard};

type Running = PyroscopeAgent<PyroscopeAgentRunning>;

/// Profiler failures omit endpoint details and credentials.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The pprof interval timer requires a nonzero number of microseconds.
    #[error("sample_rate must be between 1 and 1000000 samples per second")]
    SampleRate,
    /// A profile destination must be an HTTP(S) base URL.
    #[error("pass an HTTP(S) server_address and supply credentials separately")]
    ServerAddress,
    /// The native agent could not start. Only one CPU sampler can run per process.
    #[error("could not start the Pyroscope CPU profiler")]
    Start,
    /// The agent could not stop its worker.
    #[error("could not stop the Pyroscope CPU profiler")]
    Stop,
    /// The active profiler could not update the current thread's labels.
    #[error("could not update Pyroscope thread tags")]
    Tag,
}

/// The settings shared with Python's `PyroscopeProfiler`.
#[derive(Clone)]
pub struct PyroscopeProfilerOptions {
    /// Application in the Pyroscope UI. Defaults to `roomkit`.
    pub application_name: String,
    /// Collector URL. Defaults to `http://localhost:4040`.
    pub server_address: String,
    /// Samples per second. Defaults to 100.
    pub sample_rate: u32,
    /// Labels for every profile.
    pub tags: BTreeMap<String, String>,
    /// Optional Grafana Cloud user.
    pub basic_auth_username: Option<String>,
    /// Optional Grafana Cloud API token.
    pub basic_auth_password: Option<String>,
    /// Optional tenant for a shared collector.
    pub tenant_id: Option<String>,
}

impl Default for PyroscopeProfilerOptions {
    fn default() -> Self {
        Self {
            application_name: "roomkit".to_owned(),
            server_address: "http://localhost:4040".to_owned(),
            sample_rate: 100,
            tags: BTreeMap::new(),
            basic_auth_username: None,
            basic_auth_password: None,
            tenant_id: None,
        }
    }
}

impl fmt::Debug for PyroscopeProfilerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PyroscopeProfilerOptions")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl PyroscopeProfilerOptions {
    fn builder(&self) -> Result<PyroscopeAgentBuilder, Error> {
        let url = Url::parse(&self.server_address).map_err(|_| Error::ServerAddress)?;
        if !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::ServerAddress);
        }
        if !(1..=1_000_000).contains(&self.sample_rate) {
            return Err(Error::SampleRate);
        }
        let config = PprofConfig {
            sample_rate: self.sample_rate,
        };
        let mut agent = PyroscopeAgentBuilder::new(
            self.server_address.trim_end_matches('/'),
            &self.application_name,
            self.sample_rate,
            "roomkit-providers-pyroscope",
            env!("CARGO_PKG_VERSION"),
            pprof_backend(config, BackendConfig::default()),
        )
        .tags(
            self.tags
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect(),
        );
        if let Some(user) = &self.basic_auth_username {
            agent = agent.basic_auth(
                user,
                self.basic_auth_password.as_deref().unwrap_or_default(),
            );
        }
        if let Some(tenant) = &self.tenant_id {
            agent = agent.tenant_id(tenant.clone());
        }
        Ok(agent)
    }
}

/// The process CPU sampler. Starting and stopping it repeatedly is safe.
/// Stopping waits for the last profile upload. Call it outside the audio callback.
#[derive(Default)]
pub struct PyroscopeProfiler {
    options: PyroscopeProfilerOptions,
    running: Option<Running>,
    labels: tags::Labels,
}

impl fmt::Debug for PyroscopeProfiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PyroscopeProfiler")
            .field("running", &self.running.is_some())
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl PyroscopeProfiler {
    /// Prepare a profiler. No worker or sampler runs until [`Self::start`].
    pub fn new(options: PyroscopeProfilerOptions) -> Self {
        Self {
            options,
            running: None,
            labels: tags::Labels::default(),
        }
    }

    /// Start sampling unless already running.
    ///
    /// # Errors
    /// Returns an error for invalid settings or an unavailable profiler.
    pub fn start(&mut self) -> Result<(), Error> {
        if self.running.is_none() {
            let agent = self.options.builder()?.build().map_err(|_| Error::Start)?;
            self.running = Some(agent.start().map_err(|_| Error::Start)?);
        }
        Ok(())
    }

    /// Stop the sampler and join its workers. Delivery is best effort.
    ///
    /// # Errors
    /// Returns [`Error::Stop`] if the running agent cannot stop.
    pub fn stop(&mut self) -> Result<(), Error> {
        if let Some(agent) = self.running.take() {
            agent.stop().map_err(|_| Error::Stop)?.shutdown();
        }
        Ok(())
    }
}

impl Drop for PyroscopeProfiler {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            tracing::warn!(%error, "Pyroscope shutdown failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_inactive_scopes_need_no_agent() {
        let mut profiler = PyroscopeProfiler::default();
        assert_eq!(profiler.options.application_name, "roomkit");
        assert_eq!(profiler.options.server_address, "http://localhost:4040");
        assert_eq!(profiler.options.sample_rate, 100);
        drop(profiler.tag_session(SessionTags::default()).unwrap());
        profiler.stop().unwrap();
    }

    #[test]
    fn invalid_rates_and_endpoints_fail_before_sampling() {
        for sample_rate in [0, 1_000_001, u32::MAX] {
            let mut profiler = PyroscopeProfiler::new(PyroscopeProfilerOptions {
                sample_rate,
                ..Default::default()
            });
            assert!(matches!(profiler.start(), Err(Error::SampleRate)));
            profiler.stop().unwrap();
        }
        let mut profiler = PyroscopeProfiler::new(PyroscopeProfilerOptions {
            server_address: "file:///private".to_owned(),
            basic_auth_username: Some("unprinted".to_owned()),
            ..Default::default()
        });
        assert!(matches!(profiler.start(), Err(Error::ServerAddress)));
        let text = format!("{profiler:?}");
        assert!(!text.contains("private"));
        assert!(!text.contains("unprinted"));
    }
}
