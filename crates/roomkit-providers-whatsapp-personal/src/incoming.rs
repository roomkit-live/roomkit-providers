//! Only a polling text session can hand a live, direct audio offer to a line.
//! Keep signaling and media material inside the SDK process.
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use whatsapp_rust::{
    prelude::Event,
    wacore::types::call::{CallAction, IncomingCall},
};

use crate::{Error, text::sender_id};

const MAX_AGE: Duration = Duration::from_secs(20);
const CAPACITY: usize = 8;
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

struct Offer {
    received: Instant,
    ticket: u64,
    sender: String,
    call: Box<IncomingCall>,
}

#[derive(Default)]
struct Queue {
    listening: bool,
    offers: VecDeque<Offer>,
    current: Option<Offer>,
}

impl Queue {
    fn forget(&mut self, id: &str) {
        self.offers.retain(|item| item.call.action.call_id() != id);
        if self
            .current
            .as_ref()
            .is_some_and(|item| item.call.action.call_id() == id)
        {
            self.current = None;
        }
    }
}

#[derive(Default)]
pub(super) struct Offers(Mutex<Queue>);

impl Offers {
    pub(super) fn observe(&self, event: &Event, busy: bool) {
        let mut queue = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !queue.listening {
            return;
        }
        let Event::IncomingCall(call) = event else {
            if let Event::CallEndedElsewhere(ended) = event {
                queue.forget(&ended.call_id);
            } else if matches!(event, Event::Disconnected(_)) {
                *queue = Queue::default();
            }
            return;
        };
        if let CallAction::Terminate { call_id, .. } = &call.action {
            queue.forget(call_id);
            return;
        }
        let CallAction::Offer {
            call_id,
            call_creator,
            is_video: false,
            joinable: false,
            group_jid: None,
            ..
        } = &call.action
        else {
            return;
        };
        // Use only the authenticated outer sender, never notify or caller_pn.
        // The SDK also checks this exact ringing generation during accept.
        if busy
            || call.offline
            || call.is_stale_offer()
            || call.group.is_some()
            || call.ringing_generation().is_none()
            || call_id.is_empty()
            || call.from.to_non_ad() != call_creator.to_non_ad()
            || call
                .participant
                .as_ref()
                .is_some_and(|peer| peer.to_non_ad() != call.from.to_non_ad())
        {
            return;
        }
        let Some(sender) = sender_id(&call.from, None) else {
            return;
        };
        if queue
            .offers
            .iter()
            .chain(queue.current.iter())
            .any(|item| item.call.action.call_id() == call_id)
        {
            return;
        }
        if queue.offers.len() == CAPACITY {
            queue.offers.pop_front();
        }
        queue.offers.push_back(Offer {
            received: Instant::now(),
            ticket: NEXT_TICKET.fetch_add(1, Ordering::Relaxed),
            sender,
            call: call.clone(),
        });
    }

    pub(super) fn read(&self, busy: bool) -> Option<(u64, String)> {
        let mut queue = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.listening = true;
        queue.current = None;
        if busy {
            queue.offers.clear();
            return None;
        }
        while let Some(offer) = queue.offers.pop_front() {
            if offer.received.elapsed() < MAX_AGE {
                let result = (offer.ticket, offer.sender.clone());
                queue.current = Some(offer);
                return Some(result);
            }
        }
        None
    }

    pub(super) fn take(&self, ticket: u64) -> Result<Box<IncomingCall>, Error> {
        let mut queue = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let offer = queue
            .current
            .take_if(|offer| offer.ticket == ticket)
            .filter(|offer| offer.received.elapsed() < MAX_AGE)
            .ok_or(Error::Unavailable("WhatsApp offer expired"))?;
        queue.offers.clear();
        Ok(offer.call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::prelude::Jid;

    fn direct() -> Box<IncomingCall> {
        let creator = Jid::lid("87878787");
        let mut call = IncomingCall::builder()
            .from(creator.clone().with_device(2))
            .stanza_id("s".to_owned())
            .offline(false)
            .action(CallAction::Offer {
                call_id: "id".to_owned(),
                call_creator: creator,
                caller_pn: Some(Jid::pn("12025550123")),
                caller_country_code: None,
                device_class: None,
                joinable: false,
                is_video: false,
                audio: vec![],
                group_jid: None,
            })
            .build();
        call.set_ringing_generation(1);
        Box::new(call)
    }

    #[test]
    fn exact_live_offer_once_on_the_same_connection() -> Result<(), Error> {
        let offers = Offers::default();
        let event = Event::IncomingCall(direct());
        offers.observe(&event, false);
        assert_eq!(offers.read(false), None);
        offers.observe(&event, true);
        assert_eq!(offers.read(false), None);
        offers.observe(&event, false);
        let (ticket, sender) = offers.read(false).ok_or(Error::Invalid("no call"))?;
        assert_eq!(sender, "87878787@lid");
        let other = Offers::default();
        other.read(false);
        other.observe(&event, false);
        other.read(false);
        assert!(other.take(ticket).is_err());
        assert!(offers.take(ticket + 1).is_err());
        assert_eq!(offers.take(ticket)?.ringing_generation(), Some(1));
        assert!(offers.take(ticket).is_err());
        Ok(())
    }

    #[test]
    fn ignore_unsafe_or_stale_offers() {
        let offers = Offers::default();
        offers.read(false);
        let mut variants = vec![direct(); 7];
        for (index, call) in variants.iter_mut().enumerate() {
            if let CallAction::Offer {
                is_video,
                group_jid,
                joinable,
                ..
            } = &mut call.action
            {
                match index {
                    0 => *is_video = true,
                    1 => *group_jid = Some(Jid::group("123")),
                    2 => *joinable = true,
                    3 => call.from = Jid::lid("111"),
                    4 => call.call_ended = true,
                    5 => call.offline = true,
                    _ => call.participant = Some(Jid::lid("222")),
                }
            }
            offers.observe(&Event::IncomingCall(call.clone()), false);
            assert_eq!(offers.read(false), None);
        }
    }

    #[test]
    fn cannot_accept_after_hangup_or_expiry() -> Result<(), Error> {
        let offers = Offers::default();
        offers.read(false);
        for ended in [true, false] {
            offers.observe(&Event::IncomingCall(direct()), false);
            let (ticket, _) = offers.read(false).ok_or(Error::Invalid("no offer"))?;
            if ended {
                let mut bye = direct();
                bye.action = CallAction::Terminate {
                    call_id: "id".to_owned(),
                    call_creator: bye.from.clone(),
                    reason: None,
                    duration: None,
                    audio_duration: None,
                };
                offers.observe(&Event::IncomingCall(bye), false);
            } else if let Some(offer) = offers
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .current
                .as_mut()
            {
                offer.received -= MAX_AGE;
            }
            assert!(offers.take(ticket).is_err());
        }
        Ok(())
    }
}
