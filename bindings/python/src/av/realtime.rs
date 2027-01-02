//! A realtime channel borrows an existing call and owns only the attachment.
use super::{Call, Inner, LABEL, Leg, config::Control, failure, get, invalid};
use crate::{fork::Kept, runtime};
use pyo3::prelude::*;
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceAudio, VoiceSession, VoiceSessionOptions, VoiceSessionState},
};
use std::sync::Arc;

impl Inner {
    pub(super) fn accept<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        ids: (String, &str, &str, &str),
    ) -> PyResult<Bound<'py, PyAny>> {
        if !matches!(self.control, Control::Realtime) {
            return Err(invalid("expected a realtime transport"));
        }
        let backend = Arc::clone(&self.backend);
        let leg = Arc::clone(&get(&call.0)?.voice);
        let (id, room, participant, channel) = ids;
        let session = Arc::new(VoiceSession::new(
            id,
            RoomId::new(room).map_err(invalid)?,
            ParticipantId::new(participant).map_err(invalid)?,
            ChannelId::new(channel).map_err(invalid)?,
            VoiceSessionOptions {
                state: VoiceSessionState::Active,
                ..Default::default()
            },
        ));
        runtime::call(py, LABEL, async move {
            backend
                .voice
                .accept_shared(Arc::clone(&session), leg)
                .await
                .map_err(failure)?;
            Ok(Call(Kept::new(Leg::new(&backend, session))))
        })
    }
    pub(super) fn play<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        data: Vec<u8>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&self.backend.voice);
        let session = Arc::clone(&get(&call.0)?.voice);
        runtime::call(py, LABEL, async move {
            backend
                .send_audio(&session, VoiceAudio::Bytes(data.into()))
                .await
                .map_err(failure)
        })
    }
}
