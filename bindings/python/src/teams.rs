//! A RoomKit Teams provider over any Teams provider of the contract (RFC
//! Appendix A.6): one native class holds it, whatever its vendor.
//!
//! The package keeps the conversation store in Python, where a store of the
//! host's own is awaited: the bridge never calls into Python from its
//! workers. The native provider gives the calls that need no store: a send
//! to a reference, a conversation started with its reference, the roster
//! of an activity. A send crosses as a Messenger provider's does, with how
//! long its request took (`roomkit.delivery.send_ms`). A call Python's
//! provider raises from comes back as the exception itself, of Python's
//! builtin class where the error names one, which the package raises. A
//! signature check blocks while it fetches what it checks against, the
//! interpreter's lock let go.

use std::marker::PhantomData;
use std::sync::Arc;

use pyo3::IntoPyObjectExt;
use pyo3::exceptions::{
    PyAttributeError, PyKeyError, PyNotImplementedError, PyPermissionError, PyRuntimeError,
    PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use roomkit::providers::teams::TeamsProvider;
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit::{ChannelError, ClassedError};
use roomkit_core::model::{Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::ReplayWaits;
use serde_json::Value;

use super::errors::{Failure, guarded};
use super::fork::{self, Kept};
use super::provider::written;
use super::runtime;
use super::sms::raised;
use super::teams_vendor::{self, Called, TeamsVendor};

/// The measure a send writes of its request.
const SEND_MS: &str = "roomkit.delivery.send_ms";

/// What a call gave, as it crosses: its value, or the exception Python's
/// provider raises in its place, which the package raises.
enum Given<T> {
    Value(T),
    Raised(ChannelError),
}

impl<T> From<Result<T, ChannelError>> for Given<T> {
    fn from(given: Result<T, ChannelError>) -> Self {
        given.map_or_else(Self::Raised, Self::Value)
    }
}

impl<'py, T: IntoPyObject<'py>> IntoPyObject<'py> for Given<T> {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        match self {
            Self::Value(value) => value.into_bound_py_any(py),
            Self::Raised(error) => Ok(exception_of(py, error)
                .into_value(py)
                .into_bound(py)
                .into_any()),
        }
    }
}

/// `error` as the exception Python's provider raises: of Python's builtin
/// class where the error names one Python has, a `RuntimeError` for a class
/// of a package the binding has not, in its words.
pub(crate) fn exception_of(py: Python<'_>, error: ChannelError) -> PyErr {
    let Some(classed) = error.downcast_ref::<ClassedError>() else {
        return raised(py, error, "teams");
    };
    let said = classed.error().to_string();
    match classed.class() {
        "ValueError" => PyValueError::new_err(said),
        "TypeError" => PyTypeError::new_err(said),
        "AttributeError" => PyAttributeError::new_err(said),
        "PermissionError" => PyPermissionError::new_err(said),
        "NotImplementedError" => PyNotImplementedError::new_err(said),
        // A KeyError says its key quoted: the key is what it is raised of.
        "KeyError" => {
            let key = said
                .strip_prefix('\'')
                .and_then(|said| said.strip_suffix('\''));
            PyKeyError::new_err(key.unwrap_or(&said).to_owned())
        }
        _ => PyRuntimeError::new_err(said),
    }
}

/// A Teams provider as the class holds it, whatever its vendor.
trait HeldTeams: Send + Sync {
    fn dyn_name(&self) -> &str;

    fn dyn_changes_by_provider_message_id(&self) -> bool;

    fn dyn_verified(&self, payload: &[u8], signature: &str) -> bool;

    fn dyn_sent_to<'a>(
        &'a self,
        reference: &'a Metadata,
        event: &'a RoomEvent,
    ) -> Called<'a, ProviderResult>;

    fn dyn_personal<'a>(
        &'a self,
        service_url: &'a str,
        user_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<teams_vendor::Kept, ChannelError>>;

    fn dyn_channel<'a>(
        &'a self,
        service_url: &'a str,
        channel_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<teams_vendor::Kept, ChannelError>>;

    fn dyn_member<'a>(
        &'a self,
        activity: &'a Metadata,
        member_id: &'a str,
    ) -> Called<'a, Result<Option<Value>, ChannelError>>;

    fn dyn_members<'a>(
        &'a self,
        activity: &'a Metadata,
        max_count: Option<usize>,
    ) -> Called<'a, Result<Value, ChannelError>>;

    fn dyn_close(&self) -> Called<'_, ()>;
}

/// The provider of the Teams vendor `V`, as the class holds it.
struct Holding<V: TeamsVendor> {
    provider: V::Provider,
    vendor: PhantomData<fn() -> V>,
}

impl<V: TeamsVendor> HeldTeams for Holding<V> {
    fn dyn_name(&self) -> &str {
        self.provider.name()
    }

    fn dyn_changes_by_provider_message_id(&self) -> bool {
        self.provider.changes_by_provider_message_id()
    }

    fn dyn_verified(&self, payload: &[u8], signature: &str) -> bool {
        V::verified(&self.provider, payload, signature)
    }

    fn dyn_sent_to<'a>(
        &'a self,
        reference: &'a Metadata,
        event: &'a RoomEvent,
    ) -> Called<'a, ProviderResult> {
        V::sent_to(&self.provider, reference, event)
    }

    fn dyn_personal<'a>(
        &'a self,
        service_url: &'a str,
        user_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<teams_vendor::Kept, ChannelError>> {
        V::personal_created(&self.provider, service_url, user_id, tenant_id)
    }

    fn dyn_channel<'a>(
        &'a self,
        service_url: &'a str,
        channel_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<teams_vendor::Kept, ChannelError>> {
        V::channel_created(&self.provider, service_url, channel_id, tenant_id)
    }

    fn dyn_member<'a>(
        &'a self,
        activity: &'a Metadata,
        member_id: &'a str,
    ) -> Called<'a, Result<Option<Value>, ChannelError>> {
        V::member(&self.provider, activity, member_id)
    }

    fn dyn_members<'a>(
        &'a self,
        activity: &'a Metadata,
        max_count: Option<usize>,
    ) -> Called<'a, Result<Value, ChannelError>> {
        V::members(&self.provider, activity, max_count)
    }

    fn dyn_close(&self) -> Called<'_, ()> {
        Box::pin(self.provider.close())
    }
}

/// A Teams provider, as Python holds it.
#[pyclass(name = "_TeamsProvider", frozen, module = "roomkit_providers._native")]
pub(crate) struct PythonTeamsProvider {
    provider: Kept<Arc<dyn HeldTeams>>,
    name: String,
    label: String,
    changes_by_provider_message_id: bool,
    /// The waits a replay kept, for one.
    waits: Option<ReplayWaits>,
}

impl std::fmt::Debug for PythonTeamsProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PythonTeamsProvider")
            .field("provider", &self.name)
            .finish_non_exhaustive()
    }
}

impl PythonTeamsProvider {
    /// `provider`, the Teams vendor `V`'s, as Python holds it, with the
    /// waits a replay keeps, for one.
    pub(crate) fn holding<V: TeamsVendor>(
        provider: V::Provider,
        waits: Option<ReplayWaits>,
    ) -> Self {
        let provider: Arc<dyn HeldTeams> = Arc::new(Holding::<V> {
            provider,
            vendor: PhantomData,
        });
        Self {
            name: provider.dyn_name().to_owned(),
            label: V::LABEL.to_owned(),
            changes_by_provider_message_id: provider.dyn_changes_by_provider_message_id(),
            provider: Kept::new(provider),
            waits,
        }
    }

    /// The name the provider goes by.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    fn held(&self) -> PyResult<&Arc<dyn HeldTeams>> {
        let held = self.provider.get();
        held.ok_or_else(|| PyRuntimeError::new_err("the provider was released"))
    }
}

/// The JSON object `json` writes, refused as the provider's failure.
fn object_of(py: Python<'_>, json: &str, what: &str, label: &str) -> PyResult<Metadata> {
    let read: Value = serde_json::from_str(json).map_err(|error| {
        Failure::refused(&format!("the {what} does not read: {error}"), label).raised(py)
    })?;
    if let Value::Object(members) = read {
        return Ok(members);
    }
    Err(Failure::refused(&format!("the {what} is no JSON object"), label).raised(py))
}

/// A conversation started, its reference as JSON text.
fn reference_written(kept: teams_vendor::Kept) -> Result<(String, String), ChannelError> {
    let (id, reference) = kept;
    Ok((id, serde_json::to_string(&reference)?))
}

#[pymethods]
impl PythonTeamsProvider {
    #[getter(name)]
    fn said_name(&self) -> &str {
        &self.name
    }

    /// The label the provider's failures carry.
    #[getter]
    fn label(&self) -> &str {
        &self.label
    }

    /// Whether the provider edits and deletes an activity it sent by the
    /// ids Teams gave it (RFC §6.6).
    #[getter]
    const fn changes_by_provider_message_id(&self) -> bool {
        self.changes_by_provider_message_id
    }

    /// The waits a replay kept instead of taking them, in seconds.
    fn _waits(&self) -> Vec<f64> {
        self.waits
            .as_ref()
            .map(ReplayWaits::taken)
            .unwrap_or_default()
    }

    /// Whether `signature` authenticates `payload`, as the vendor's check
    /// decides it, the interpreter's lock let go while it may block.
    fn verify_signature(&self, py: Python<'_>, payload: &[u8], signature: &str) -> PyResult<bool> {
        guarded(py, &self.label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let payload = payload.to_vec();
            let signature = signature.to_owned();
            Ok(py.detach(move || provider.dyn_verified(&payload, &signature)))
        })
    }

    /// Sends the event `event_json` writes to the conversation
    /// `reference_json` refers to: an awaitable of the result as JSON and of
    /// how long each request the provider measured took, in milliseconds.
    fn send_to_reference<'py>(
        &self,
        py: Python<'py>,
        reference_json: &str,
        event_json: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let reference = object_of(py, reference_json, "reference", &label)?;
            let event: RoomEvent = serde_json::from_str(event_json).map_err(|error| {
                Failure::refused(&format!("the event does not read: {error}"), &label).raised(py)
            })?;
            runtime::call(py, &label, async move {
                let measures = Arc::new(MockTelemetryProvider::default());
                let given: Arc<dyn TelemetryProvider> =
                    Arc::<MockTelemetryProvider>::clone(&measures);
                let sent = with_telemetry(given, provider.dyn_sent_to(&reference, &event)).await;
                let send_ms: Vec<f64> = measures
                    .metrics()
                    .into_iter()
                    .filter_map(|(name, value, ..)| (name == SEND_MS).then_some(value))
                    .collect();
                Ok((written(&sent, "the result")?, send_ms))
            })
        })
    }

    /// Starts a personal conversation: an awaitable of its id and its
    /// reference as JSON, or of what Python's provider raises.
    #[pyo3(signature = (service_url, user_id, tenant_id = None))]
    fn create_personal<'py>(
        &self,
        py: Python<'py>,
        service_url: String,
        user_id: String,
        tenant_id: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                let created = provider
                    .dyn_personal(&service_url, &user_id, tenant_id)
                    .await;
                Ok(Given::from(created.and_then(reference_written)))
            })
        })
    }

    /// Starts a conversation in a channel: as `create_personal`.
    #[pyo3(signature = (service_url, channel_id, tenant_id = None))]
    fn create_channel<'py>(
        &self,
        py: Python<'py>,
        service_url: String,
        channel_id: String,
        tenant_id: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                let created = provider
                    .dyn_channel(&service_url, &channel_id, tenant_id)
                    .await;
                Ok(Given::from(created.and_then(reference_written)))
            })
        })
    }

    /// The member `member_id` of the conversation the activity
    /// `activity_json` came from: an awaitable of the member as JSON, None,
    /// or what Python's provider raises.
    fn get_member<'py>(
        &self,
        py: Python<'py>,
        activity_json: &str,
        member_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let activity = object_of(py, activity_json, "activity", &label)?;
            runtime::call(py, &label, async move {
                let member = provider.dyn_member(&activity, &member_id).await;
                let member = member.map(|member| member.map(|member| member.to_string()));
                Ok(Given::from(member))
            })
        })
    }

    /// The members of the conversation the activity `activity_json` came
    /// from, `max_count` at most: an awaitable of their list as JSON, or
    /// what Python's provider raises.
    #[pyo3(signature = (activity_json, max_count = None))]
    fn list_members<'py>(
        &self,
        py: Python<'py>,
        activity_json: &str,
        max_count: Option<i64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            fork::ensure_unforked()?;
            let provider = Arc::clone(self.held()?);
            let activity = object_of(py, activity_json, "activity", &label)?;
            // Python stops once it holds as many members as asked: a count
            // below one stops after the first, as zero does.
            let max_count = max_count.map(|most| usize::try_from(most).unwrap_or(0));
            runtime::call(py, &label, async move {
                let members = provider.dyn_members(&activity, max_count).await;
                Ok(Given::from(members.map(|members| members.to_string())))
            })
        })
    }

    /// Releases what the provider holds, as Rust's `close()`.
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let label = self.label.clone();
        guarded(py, &label, || {
            let provider = Arc::clone(self.held()?);
            runtime::call(py, &label, async move {
                provider.dyn_close().await;
                Ok(())
            })
        })
    }
}
