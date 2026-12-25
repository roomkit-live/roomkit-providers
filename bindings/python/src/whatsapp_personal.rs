//! Python bindings for the `WhatsApp` Personal provider.

use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::PyBytes,
};
use roomkit_providers_whatsapp_personal as provider;

type Group = (String, Option<String>, Option<u32>, bool);
type Participant = (String, bool, bool);
type GroupMetadata = (Group, Option<String>, bool, Vec<Participant>);
type VideoFrame<'py> = (Bound<'py, PyBytes>, bool, u8, u32);

fn group_row(group: provider::Group) -> Group {
    (group.jid, group.name, group.size, group.is_community)
}

fn to_python(error: provider::Error) -> PyErr {
    match error {
        provider::Error::Invalid(message) => PyValueError::new_err(message),
        provider::Error::Unavailable(message) => PyRuntimeError::new_err(message),
        provider::Error::Io(error) => error.into(),
    }
}

#[pyclass(
    frozen,
    name = "_WhatsAppIncomingText",
    module = "roomkit_providers._native"
)]
struct IncomingText(provider::IncomingText);

#[pymethods]
impl IncomingText {
    #[getter]
    fn media_kind(&self) -> Option<&'static str> {
        self.0.media_kind()
    }
    #[getter]
    fn sender_id(&self) -> &str {
        &self.0.sender_id
    }
    #[getter]
    fn raw_jid(&self) -> &str {
        &self.0.raw_jid
    }
    #[getter]
    fn chat_jid(&self) -> &str {
        &self.0.chat_jid
    }
    #[getter]
    fn is_group(&self) -> bool {
        self.0.is_group
    }
    #[getter]
    fn mentioned_jids(&self) -> Vec<String> {
        self.0.group_context.mentioned_jids.clone()
    }
    #[getter]
    fn mentions_self(&self) -> bool {
        self.0.group_context.mentions_self
    }
    #[getter]
    fn quoted_message_id(&self) -> Option<&str> {
        self.0.group_context.quoted_message_id.as_deref()
    }
    #[getter]
    fn quoted_sender_jid(&self) -> Option<&str> {
        self.0.group_context.quoted_sender_jid.as_deref()
    }
    #[getter]
    fn is_reply_to_assistant(&self) -> bool {
        self.0.group_context.is_reply_to_assistant
    }
    #[getter]
    fn is_from_me(&self) -> bool {
        self.0.is_from_me
    }
    #[getter]
    fn is_offline(&self) -> bool {
        self.0.is_offline
    }
    #[getter]
    fn message_id(&self) -> &str {
        &self.0.message_id
    }
    #[getter]
    fn poll_id(&self) -> Option<&str> {
        self.0.poll_id.as_deref()
    }
    #[getter]
    fn button_reply(&self) -> Option<(String, String)> {
        self.0.button_reply.clone()
    }
    #[getter]
    fn timestamp(&self) -> i64 {
        self.0.timestamp
    }
    #[getter]
    fn push_name(&self) -> &str {
        &self.0.push_name
    }
    #[getter]
    fn body(&self) -> &str {
        &self.0.body
    }
}

#[pyclass(
    frozen,
    name = "_WhatsAppPendingText",
    module = "roomkit_providers._native"
)]
struct PendingText(provider::PendingText);

#[pymethods]
impl PendingText {
    fn poll(&self) -> Option<(&'static str, Option<String>)> {
        self.0.poll()
    }
    #[getter]
    fn typing_route(&self) -> Option<&'static str> {
        self.0.typing_route()
    }
    fn cancel(&self) {
        self.0.cancel();
    }
}

#[pyclass(
    frozen,
    name = "_WhatsAppPendingMedia",
    module = "roomkit_providers._native"
)]
struct PendingMedia(provider::PendingMedia);

#[pymethods]
impl PendingMedia {
    fn poll<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyBytes>>> {
        self.0
            .poll()
            .map(|data| data.map(|value| PyBytes::new(py, &value)))
            .map_err(to_python)
    }

    fn cancel(&self) {
        self.0.cancel();
    }
}

#[pyclass(
    frozen,
    name = "_WhatsAppSession",
    module = "roomkit_providers._native"
)]
struct Session(provider::Session);

#[pymethods]
impl Session {
    #[new]
    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "Keyword-only switches for Python callers"
    )]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "PyO3 extracts a Python path as an owned PathBuf"
    )]
    #[pyo3(signature = (directory, account=None, *, device_name="RoomKit", text_groups=None, live_only=false, self_chat=false, own_group_messages=false, group_media=false, private_media=false, delivery_receipts=false, offline_grace=0))]
    fn new(
        directory: std::path::PathBuf,
        account: Option<String>,
        device_name: &str,
        text_groups: Option<bool>,
        live_only: bool,
        self_chat: bool,
        own_group_messages: bool,
        group_media: bool,
        private_media: bool,
        delivery_receipts: bool,
        offline_grace: u32,
    ) -> PyResult<Self> {
        let text = text_groups.map(|groups| provider::TextOptions {
            groups,
            live_only,
            self_chat,
            own_group_messages,
            group_media,
            private_media,
            delivery_receipts,
            offline_grace: std::time::Duration::from_secs(offline_grace.into()),
        });
        provider::Session::open(&directory, account, device_name, text)
            .map(Self)
            .map_err(to_python)
    }

    #[staticmethod]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "PyO3 extracts a Python path as an owned PathBuf"
    )]
    #[pyo3(signature = (directory, account, *, device_name="RoomKit", local_only=false))]
    fn unlink(
        directory: std::path::PathBuf,
        account: String,
        device_name: &str,
        local_only: bool,
    ) -> PyResult<Self> {
        provider::Session::unlink(&directory, account, device_name, local_only)
            .map(Self)
            .map_err(|error| match error {
                provider::Error::Unavailable(message) => {
                    pyo3::exceptions::PyBlockingIOError::new_err(message)
                }
                other @ (provider::Error::Invalid(_) | provider::Error::Io(_)) => to_python(other),
            })
    }

    #[getter]
    fn line_busy(&self) -> bool {
        self.0.line_busy()
    }

    fn read_call(&self) -> PyResult<Option<(u64, String)>> {
        self.0.read_call().map_err(to_python)
    }

    fn read_av_call(&self) -> PyResult<Option<(u64, String, bool)>> {
        self.0.read_av_call().map_err(to_python)
    }

    fn read_call_event(&self) -> PyResult<Option<&'static str>> {
        self.0.read_call_event().map_err(to_python)
    }

    fn answer_call(&self, ticket: u64) -> PyResult<Self> {
        self.0.answer_call(ticket).map(Self).map_err(to_python)
    }

    fn answer_video_call(&self, ticket: u64) -> PyResult<Self> {
        self.0
            .answer_video_call(ticket)
            .map(Self)
            .map_err(to_python)
    }

    fn open_line(&self) -> PyResult<Self> {
        self.0.open_line().map(Self).map_err(to_python)
    }
    fn download_group_media(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> PyResult<PendingMedia> {
        self.0
            .download_group_media(chat, sender, id, kind)
            .map(PendingMedia)
            .map_err(to_python)
    }

    fn download_private_media(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> PyResult<PendingMedia> {
        self.0
            .download_private_media(chat, sender, id, kind)
            .map(PendingMedia)
            .map_err(to_python)
    }

    fn read_text(&self) -> PyResult<Option<IncomingText>> {
        self.0
            .read_text()
            .map(|item| item.map(IncomingText))
            .map_err(to_python)
    }
    fn send_text(&self, to: &str, body: String) -> PyResult<PendingText> {
        self.0
            .send_text(to, body)
            .map(PendingText)
            .map_err(to_python)
    }
    fn send_voice_note(&self, to: &str, pcm: &[u8], sample_rate: u32) -> PyResult<PendingText> {
        self.0
            .send_voice_note(to, pcm, sample_rate)
            .map(PendingText)
            .map_err(to_python)
    }
    fn send_recording(&self, to: &str, is_recording: bool) -> PyResult<PendingText> {
        self.0
            .send_recording(to, is_recording)
            .map(PendingText)
            .map_err(to_python)
    }
    fn reply_text(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        body: String,
    ) -> PyResult<PendingText> {
        self.0
            .reply_text(chat, sender, id, body)
            .map(PendingText)
            .map_err(to_python)
    }
    fn send_buttons(
        &self,
        to: &str,
        body: String,
        buttons: Vec<(String, String, String)>,
    ) -> PyResult<PendingText> {
        let actions = buttons
            .into_iter()
            .map(|(label, kind, value)| {
                let action = match kind.as_str() {
                    "reply" => provider::ButtonAction::Reply(value),
                    "url" => provider::ButtonAction::Url(value),
                    _ => return Err(PyValueError::new_err("Unsupported WhatsApp button")),
                };
                Ok((label, action))
            })
            .collect::<PyResult<Vec<_>>>()?;
        self.0
            .send_card(to, body, actions)
            .map(PendingText)
            .map_err(to_python)
    }
    fn send_typing(&self, to: &str, is_typing: bool) -> PyResult<PendingText> {
        self.0
            .send_typing(to, is_typing)
            .map(PendingText)
            .map_err(to_python)
    }
    fn mark_read(&self, chat: &str, sender: &str, id: &str) -> PyResult<PendingText> {
        self.0
            .mark_read(chat, sender, id)
            .map(PendingText)
            .map_err(to_python)
    }
    fn send_self_poll(&self, question: String, choices: Vec<String>) -> PyResult<PendingText> {
        self.0
            .send_self_poll(question, choices)
            .map(PendingText)
            .map_err(to_python)
    }
    fn react_to_group(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> PyResult<PendingText> {
        self.0
            .react_to_group(chat, sender, id, emoji)
            .map(PendingText)
            .map_err(to_python)
    }
    fn react_to_private(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> PyResult<PendingText> {
        self.0
            .react_to_private(chat, sender, id, emoji)
            .map(PendingText)
            .map_err(to_python)
    }
    fn react_to_self(&self, id: &str, emoji: String) -> PyResult<PendingText> {
        self.0
            .react_to_self(id, emoji)
            .map(PendingText)
            .map_err(to_python)
    }
    fn send_text_once(&self, number: &str, body: String) -> PyResult<PendingText> {
        self.0
            .send_text_once(number, body)
            .map(PendingText)
            .map_err(to_python)
    }
    #[getter]
    fn state(&self) -> &'static str {
        self.0.state()
    }
    #[getter]
    fn hangup_status(&self) -> Option<&'static str> {
        self.0.hangup_status()
    }
    #[getter]
    fn failure(&self) -> Option<&'static str> {
        self.0.failure()
    }
    #[getter]
    fn finished(&self) -> bool {
        self.0.finished()
    }
    #[getter]
    fn qr(&self) -> Option<String> {
        self.0.qr()
    }
    #[getter]
    fn account(&self) -> Option<String> {
        self.0.account()
    }
    #[getter]
    fn contacts(&self) -> Option<Vec<(String, String)>> {
        self.0.contacts()
    }
    fn dial(&self, number: &str) -> PyResult<()> {
        self.0.dial(number).map_err(to_python)
    }
    fn dial_video(&self, number: &str) -> PyResult<()> {
        self.0.dial_video(number).map_err(to_python)
    }
    fn load_contacts(&self) -> PyResult<()> {
        self.0.load_contacts().map_err(to_python)
    }
    fn list_groups(&self) -> PyResult<()> {
        self.0.list_groups().map_err(to_python)
    }
    #[getter]
    fn groups(&self) -> Option<Vec<Group>> {
        self.0
            .groups()
            .map(|rows| rows.into_iter().map(group_row).collect())
    }
    fn load_group_metadata(&self, jid: &str) -> PyResult<()> {
        self.0.load_group_metadata(jid).map_err(to_python)
    }
    #[getter]
    fn group_metadata(&self) -> Option<GroupMetadata> {
        self.0.group_metadata().map(|details| {
            let participants = details
                .participants
                .into_iter()
                .map(|p| (p.jid, p.is_admin, p.is_super_admin))
                .collect();
            (
                group_row(details.group),
                details.description,
                details.is_announcement,
                participants,
            )
        })
    }
    fn write(&self, pcm: &[u8]) -> PyResult<bool> {
        self.0.write(pcm).map_err(to_python)
    }
    fn read<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.0.read().map(|bytes| PyBytes::new(py, &bytes))
    }
    fn read_video<'py>(&self, py: Python<'py>) -> Option<VideoFrame<'py>> {
        self.0.read_video().map(|frame| {
            (
                PyBytes::new(py, &frame.data),
                frame.keyframe,
                frame.orientation,
                frame.timestamp,
            )
        })
    }
    fn write_video(&self, data: &[u8], timestamp: u32, orientation: u8) -> PyResult<bool> {
        self.0
            .write_video(data, timestamp, orientation)
            .map_err(to_python)
    }
    fn request_video_keyframe(&self) {
        self.0.request_video_keyframe();
    }
    fn take_video_keyframe_request(&self) -> bool {
        self.0.take_video_keyframe_request()
    }
    fn close(&self) {
        self.0.close();
    }
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<IncomingText>()?;
    module.add_class::<PendingText>()?;
    module.add_class::<PendingMedia>()?;
    module.add_class::<Session>()
}
