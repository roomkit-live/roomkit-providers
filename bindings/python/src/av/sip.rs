use super::{Call, Inner, Leg, get, invalid};
use crate::errors::Failure;
use crate::{fork::Kept, runtime};
use pyo3::exceptions::{PyRuntimeError, PyTimeoutError, PyValueError};
use pyo3::prelude::*;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_rtp::sip::{
    DialOptions, RegisterOptions, SipDigestAuth, SipVoiceBackend, TransferOptions,
};
use serde::Deserialize;
use std::{net::IpAddr, sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dial {
    to_uri: String,
    from_uri: String,
    proxy_addr: (IpAddr, u16),
    room_id: Option<String>,
    channel_id: String,
    codec: u8,
    auth: Option<(String, String)>,
    extra_headers: Vec<(String, String)>,
    timeout: f64,
}

impl Inner {
    pub(super) fn sip(&self) -> PyResult<Arc<SipVoiceBackend>> {
        match &self.control {
            super::config::Control::Sip(phone) => Ok(Arc::clone(phone)),
            super::config::Control::Rtp(_) | super::config::Control::Realtime => {
                Err(PyValueError::new_err("SIP is disabled"))
            }
        }
    }
    pub(super) fn configure(&self, auth: bool, filter: bool) -> PyResult<()> {
        let sip = self.sip()?;
        sip.set_async_auth_resolver(auth.then(|| self.queue.resolver()));
        sip.set_invite_filter(filter.then(|| self.queue.filter()));
        Ok(())
    }
    pub(super) fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let sip = self.sip()?;
        runtime::call(py, "SIP", async move {
            let addr = sip.start().await.map_err(|e| failure(&e))?;
            Ok((addr.ip().to_string(), addr.port()))
        })
    }
    pub(super) fn dial<'py>(&self, py: Python<'py>, raw: &str) -> PyResult<Bound<'py, PyAny>> {
        let sip = self.sip()?;
        let backend = Arc::clone(&self.backend);
        let dial: Dial = serde_json::from_str(raw)
            .map_err(|_| PyValueError::new_err("invalid SIP dial options"))?;
        let options = DialOptions {
            room_id: dial
                .room_id
                .map(roomkit::model::RoomId::new)
                .transpose()
                .map_err(invalid)?,
            channel_id: dial.channel_id,
            codec: dial.codec,
            timeout: Duration::try_from_secs_f64(dial.timeout).map_err(invalid)?,
            auth: dial
                .auth
                .map(|(user, secret)| SipDigestAuth::new(user, secret)),
            extra_headers: dial.extra_headers,
        };
        runtime::call(py, "SIP", async move {
            let session = sip
                .dial(
                    &dial.to_uri,
                    &dial.from_uri,
                    dial.proxy_addr.into(),
                    options,
                )
                .await
                .map_err(|e| failure(&e))?;
            Ok(Call(Kept::new(Leg::new(&backend, session))))
        })
    }
    pub(super) fn register<'py>(
        &self,
        py: Python<'py>,
        addr: (&str, u16),
        username: String,
        password: String,
        domain: Option<String>,
        expires: u32,
    ) -> PyResult<Bound<'py, PyAny>> {
        let sip = self.sip()?;
        let addr = (addr.0.parse::<IpAddr>().map_err(invalid)?, addr.1).into();
        runtime::call(py, "SIP", async move {
            sip.register(
                addr,
                &username,
                &password,
                RegisterOptions { domain, expires },
            )
            .await
            .map_err(|e| failure(&e))
        })
    }
    pub(super) fn transfer<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        target: String,
        seconds: f64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let sip = self.sip()?;
        let session = Arc::clone(&get(&call.0)?.voice);
        let timeout = Duration::try_from_secs_f64(seconds).map_err(invalid)?;
        runtime::call(py, "SIP", async move {
            sip.blind_transfer(&session, &target, TransferOptions { timeout })
                .await
                .map_err(|e| failure(&e))
        })
    }
}

// Keep the exceptions used by existing Python dial and registration handlers.
// A transaction deadline is distinct from a final SIP response such as 486.
fn failure(error: &roomkit::ChannelError) -> Failure {
    let kind = error
        .downcast_ref::<std::io::Error>()
        .map(std::io::Error::kind);
    let detail = ProviderError::new(
        error.to_string(),
        ProviderErrorOptions {
            provider: "SIP".into(),
            ..ProviderErrorOptions::default()
        },
    );
    if kind == Some(std::io::ErrorKind::InvalidInput) {
        Failure::translated(detail, |_, e| Ok(PyValueError::new_err(e.message.clone())))
    } else if kind == Some(std::io::ErrorKind::TimedOut) {
        Failure::translated(detail, |_, e| {
            Ok(PyTimeoutError::new_err(e.message.clone()))
        })
    } else {
        Failure::translated(detail, |_, e| {
            Ok(PyRuntimeError::new_err(e.message.clone()))
        })
    }
}
