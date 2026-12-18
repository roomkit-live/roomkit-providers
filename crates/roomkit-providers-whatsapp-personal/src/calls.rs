//! Direct calls, from an approved number or incoming ticket to hangup.
use std::{sync::Arc, time::Duration};
use tokio::{sync::watch, time::sleep};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    CallError, async_channel,
    prelude::{Client, Jid},
    wacore::{iq::usync::IsOnWhatsAppResult, types::call::IncomingCall},
};

use crate::{Command, Error, Session, Status, address::destination, hangup, video};

const FRAME_BYTES: usize = 960 * 2;

pub(super) enum Target {
    Dial(Jid),
    Answer(Box<IncomingCall>),
}

impl Session {
    /// Place one audio call to an international number in E.164 format.
    ///
    /// # Errors
    /// Returns an error if the number is invalid or the line is unavailable.
    pub fn dial(&self, number: &str) -> Result<(), Error> {
        let peer = destination(number).ok_or(Error::Invalid("Expected E.164"))?;
        self.send(Command::Call(Target::Dial(peer), None))
    }

    /// Place one direct video call with Opus audio and H.264 video.
    ///
    /// # Errors
    /// Returns an error if the number is invalid or the line is unavailable.
    pub fn dial_video(&self, number: &str) -> Result<(), Error> {
        let peer = destination(number).ok_or(Error::Invalid("Expected E.164"))?;
        let (video, ports) = video::channels();
        self.send(Command::Call(Target::Dial(peer), Some(ports)))?;
        self.video.get_or_init(|| video);
        Ok(())
    }

    /// Start listening for direct voice offers and read the next ticket and
    /// caller (E.164 or LID). Reading again discards the previous offer.
    ///
    /// # Errors
    /// Returns an error outside a messaging session.
    pub fn read_call(&self) -> Result<Option<(u64, String)>, Error> {
        let text = self.messaging()?;
        if self.state() != "ready" || self.stop.is_cancelled() {
            return Ok(None);
        }
        Ok(text.offers.read(text.line_busy()))
    }

    /// Opt in to direct audio and video offers. The last item is true for video.
    /// Each poll replaces any previously authorized ticket.
    ///
    /// # Errors
    /// Returns an error outside a messaging session.
    pub fn read_av_call(&self) -> Result<Option<(u64, String, bool)>, Error> {
        let text = self.messaging()?;
        Ok(text.offers.poll(text.line_busy(), true))
    }

    /// Read one diagnostic code without consuming an offer or exposing a caller.
    ///
    /// # Errors
    /// Returns an error outside a messaging session.
    pub fn read_call_event(&self) -> Result<Option<&'static str>, Error> {
        Ok(self.messaging()?.offers.read_event())
    }

    /// Accept just the offer authorized by the caller on this text connection.
    ///
    /// # Errors
    /// Returns an error if the ticket expired or the line is unavailable.
    pub fn answer_call(&self, ticket: u64) -> Result<Self, Error> {
        self.answer(ticket, false)
    }

    /// Answer an explicitly authorized video offer on its original text connection.
    ///
    /// # Errors
    /// Returns an error for an audio ticket, an expired offer or an unavailable line.
    pub fn answer_video_call(&self, ticket: u64) -> Result<Self, Error> {
        self.answer(ticket, true)
    }

    fn answer(&self, ticket: u64, video: bool) -> Result<Self, Error> {
        if self.state() != "ready" {
            return Err(Error::Unavailable("WhatsApp not ready"));
        }
        let offer = self.messaging()?.offers.take(ticket, video)?;
        let line = self.open_line()?;
        let ports = video.then(|| {
            let (media, ports) = video::channels();
            line.video.get_or_init(|| media);
            ports
        });
        // use_line verifies the account and connection before handling the command.
        line.queue(Command::Call(Target::Answer(offer), ports))?;
        Ok(line)
    }

    /// Queue 60 ms of mono PCM16 little-endian audio at 16 kHz. Returns false if full.
    ///
    /// # Errors
    /// Returns an error if the frame has the wrong length.
    pub fn write(&self, pcm: &[u8]) -> Result<bool, Error> {
        if pcm.len() != FRAME_BYTES {
            return Err(Error::Invalid("Expected 60 ms of mono PCM16 at 16 kHz"));
        }
        let samples = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .collect();
        Ok(self.mic.try_send(samples).is_ok())
    }

    /// Take the next available little-endian PCM16 audio frame.
    pub fn read(&self) -> Option<Vec<u8>> {
        let samples = self.speaker.try_recv().ok()?;
        let bytes: Vec<u8> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
        Some(bytes)
    }

    /// Result of the local termination request, if available.
    pub fn hangup_status(&self) -> Option<&'static str> {
        if let Status::Ended(status) = &*self.status.borrow() {
            Some(status)
        } else {
            None
        }
    }
}

// A newly paired device may only know its own LID. The VoIP device
// query alone need not return a mapping. Resolve only the approved PN.
async fn resolve_peer(client: &Client, peer: &Jid) -> Result<Jid, &'static str> {
    if let Some(entry) = client
        .get_lid_pn_entry(peer)
        .await
        .map_err(|_| "identity_store")?
    {
        return Ok(Jid::lid(entry.lid.as_ref()));
    }
    let rows = client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(peer))
        .await
        .map_err(|_| "lookup_failed")?;
    approved_peer(peer, &rows)
}

fn approved_peer(peer: &Jid, rows: &[IsOnWhatsAppResult]) -> Result<Jid, &'static str> {
    let [row] = rows else {
        return Err("recipient_unresolved");
    };
    if row.jid != *peer
        || row.pn_jid.as_ref().is_some_and(|pn| pn != peer)
        || row.contact_error.is_some()
        || row.lid_error.is_some()
    {
        return Err("recipient_unresolved");
    }
    if !row.is_registered {
        return Err("recipient_unavailable");
    }
    // A registered PN without an explicit LID still has the SDK's
    // device-discovery path. Never interpret phone digits as a LID.
    Ok(row
        .lid
        .clone()
        .filter(Jid::is_lid)
        .unwrap_or_else(|| peer.clone()))
}

// Never format an SDK error. Some variants carry addresses or server text.
fn call_failure(error: &CallError) -> &'static str {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Only expose known stable, non-sensitive error codes"
    )]
    match error {
        CallError::NoDevices => "no_devices",
        CallError::MissingDeviceIdentity => "missing_device_identity",
        CallError::Media("no own LID") => "missing_own_identity",
        CallError::Media("no known LID for the PN callee; cannot derive media keys") => {
            "recipient_unresolved"
        }
        CallError::Media(_) => "media_setup",
        CallError::Send(_) => "offer_send",
        CallError::Response(_) => "offer_response",
        CallError::ResponseTimeout => "offer_timeout",
        CallError::Connect(_) => "relay_connect",
        CallError::CallEndedDuringSetup => "ended_during_setup",
        CallError::Setup(_) => "call_setup",
        _ => "offer_failed",
    }
}

pub(super) async fn call(
    client: Arc<Client>,
    peer: Target,
    mic: async_channel::Receiver<Vec<i16>>,
    speaker: async_channel::Sender<Vec<i16>>,
    video: Option<video::Ports>,
    status: &watch::Sender<Status>,
    stop: &CancellationToken,
) -> Result<(), ()> {
    let voip = client.voip();
    let incoming = matches!(peer, Target::Answer(_));
    let controls = video.as_ref().map(|ports| Arc::clone(&ports.controls));
    let setup = async {
        match peer {
            Target::Dial(peer) => {
                let resolved = resolve_peer(&client, &peer).await?;
                let mut builder = voip.call(&resolved).audio_opus(mic, speaker);
                if let Some(ports) = video {
                    builder = builder.video(ports.source, ports.sink);
                }
                builder.start().await
            }
            Target::Answer(offer) => {
                let mut builder = voip.accept(&offer).audio_opus(mic, speaker);
                if let Some(ports) = video {
                    builder = builder.video(ports.source, ports.sink);
                }
                Box::pin(builder.start()).await
            }
        }
        .map_err(|error| call_failure(&error))
    };
    let handle = tokio::select! {
        biased;
        () = stop.cancelled() => return Ok(()),
        result = setup => result.map_err(|code| {
            status.send_replace(Status::Failed(code));
        })?,
    };
    status.send_replace(Status::Dialing);
    // Sending an offer is not pickup. A single device rejecting an offer
    // doesn't imply that all the recipient's devices rejected the call.
    let mut answered = false;
    let video_controls = video::drive(&handle, controls.as_deref());
    tokio::pin!(video_controls);
    let termination = loop {
        tokio::select! {
            () = stop.cancelled() => {
                break hangup::terminate(&client, &handle, answered || handle.media_connected()).await;
            }
            () = handle.wait_ended() => break "already_ended",
            never = &mut video_controls => match never {},
            () = sleep(Duration::from_millis(20)), if !answered || incoming || controls.is_some() => {
                if (incoming || controls.is_some()) && handle.group_state().is_some() {
                    break hangup::terminate(&client, &handle, true).await;
                }
                if !answered && handle.media_connected() {
                    answered = true;
                    status.send_replace(Status::Answered);
                }
            }
        }
    };
    status.send_replace(Status::Ended(termination));
    Ok(())
}

#[cfg(test)]
mod tests;
