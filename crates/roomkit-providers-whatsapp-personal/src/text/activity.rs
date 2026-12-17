//! Short-lived typing and recording updates use their own routing and deadline.
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{sync::oneshot, time::timeout};
use whatsapp_rust::prelude::{Client, Jid};

use super::{Endpoint, Outcome, PendingText};
use crate::{Error, address, ready_for};

enum Activity {
    Typing,
    Recording,
    Paused,
}

pub(super) struct Typing {
    to: Jid,
    activity: Activity,
    route: Arc<OnceLock<&'static str>>,
    result: oneshot::Sender<Outcome>,
}

// Client::send resolves a phone number before building a direct message.
// Chatstate::send writes its JID verbatim. Follow the SDK's account migration
// flag and known aliases without issuing a contact lookup on each refresh.
async fn typing_target(client: &Client, account: &str, to: Jid) -> Jid {
    if !to.is_pn() || !client.is_lid_migrated().await {
        return to;
    }
    if to.user == account {
        // A note to self must never be redirected by a contact mapping.
        return client.lid().map_or(to, |lid| lid.to_non_ad());
    }
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&to).await
        && entry.phone_number.as_ref() == to.user.as_str()
        && let Some(lid) = address::linked_id(&entry.lid)
    {
        return lid;
    }
    to
}

impl Typing {
    pub(super) async fn dispatch(self, client: &Client, account: &str) {
        let Self {
            to,
            activity,
            route,
            mut result,
        } = self;
        if !ready_for(client, account) {
            drop(result.send(("unavailable", None)));
            return;
        }
        let state = client.chatstate();
        let write = async {
            let to = typing_target(client, account, to).await;
            let _ = route.set(if to.is_lid() {
                "lid"
            } else if to.is_pn() {
                "pn"
            } else {
                "group"
            });
            match activity {
                Activity::Typing => state.send_composing(&to).await,
                Activity::Recording => state.send_recording(&to).await,
                Activity::Paused => state.send_paused(&to).await,
            }
        };
        tokio::select! {
            biased;
            () = result.closed() => (),
            outcome = timeout(Duration::from_millis(500), write) => {
                let status = match outcome {
                    Ok(Ok(())) => "sent",
                    Ok(Err(_)) => "send_failed",
                    Err(_) => "timeout",
                };
                drop(result.send((status, None)));
            }
        }
    }
}

impl Endpoint {
    pub(crate) fn send_typing(&self, recipient: &str, active: bool) -> Result<PendingText, Error> {
        let to = address::recipient(recipient, self.groups)
            .ok_or(Error::Invalid("Invalid WhatsApp recipient"))?;
        self.activity(
            to,
            if active {
                Activity::Typing
            } else {
                Activity::Paused
            },
        )
    }

    pub(crate) fn send_recording(
        &self,
        recipient: &str,
        active: bool,
    ) -> Result<PendingText, Error> {
        let to = address::recipient(recipient, false)
            .ok_or(Error::Invalid("Invalid private recipient"))?;
        self.activity(
            to,
            if active {
                Activity::Recording
            } else {
                Activity::Paused
            },
        )
    }

    fn activity(&self, to: Jid, activity: Activity) -> Result<PendingText, Error> {
        let route = Arc::new(OnceLock::new());
        let (result, pending) = PendingText::channel(Some(Arc::clone(&route)));
        self.typing
            .try_send(Typing {
                to,
                activity,
                route,
                result,
            })
            .map_err(|_| Error::Unavailable("WhatsApp typing unavailable"))?;
        Ok(pending)
    }
}

#[cfg(test)]
mod tests;
