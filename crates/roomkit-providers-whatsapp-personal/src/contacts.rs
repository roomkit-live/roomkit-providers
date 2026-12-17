//! A one-shot, local contact snapshot. Keep only saved names and routable numbers.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use whatsapp_rust::{
    WAPatchName,
    prelude::{Client, Event, EventHandler, EventInterest, EventKind, Jid},
};

use crate::{Command, Error, Session, Status, address::destination};

#[derive(Default)]
struct Contacts(Mutex<HashMap<Jid, (String, Option<Jid>)>>);

impl EventHandler for Contacts {
    fn interest(&self) -> EventInterest {
        EventInterest::of(&[EventKind::ContactUpdate, EventKind::ContactRemoved])
    }

    fn handle_event(&self, event: Arc<Event>) {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "The subscription only consumes contact updates and removals"
        )]
        match event.as_ref() {
            Event::ContactUpdate(update) if update.jid.is_pn() || update.jid.is_lid() => {
                let action = &update.action;
                let name = [action.full_name.as_deref(), action.first_name.as_deref()]
                    .into_iter()
                    .flatten()
                    .map(str::trim)
                    .find(|s| !s.is_empty());
                let mut rows = self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                rows.remove(&update.jid);
                if let Some(name) = name {
                    let pn = action
                        .pn_jid
                        .as_deref()
                        .and_then(|s| s.parse::<Jid>().ok())
                        .filter(Jid::is_pn);
                    rows.insert(update.jid.clone(), (name.to_owned(), pn));
                }
            }
            Event::ContactRemoved(update) => {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&update.jid);
            }
            _ => {}
        }
    }
}

impl Contacts {
    async fn numbers(&self, client: &Client) -> Vec<(String, String)> {
        let rows = std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let mut resolved = Vec::new();
        for (jid, (name, pn)) in rows {
            // A LID can look like a phone number. Never use its digits to dial.
            let digits = if jid.is_pn() {
                jid.user.to_string()
            } else if let Some(pn) = pn {
                pn.user.to_string()
            } else if let Ok(Some(entry)) = client.get_lid_pn_entry(&jid).await {
                entry.phone_number.to_string()
            } else {
                continue;
            };
            let number = format!("+{digits}");
            if destination(&number).is_some() {
                resolved.push((name, number));
            }
        }
        resolved.sort_unstable();
        resolved.dedup();
        resolved
    }
}

pub(super) async fn snapshot(client: &Client) -> Result<Vec<(String, String)>, ()> {
    let contacts = Arc::new(Contacts::default());
    let subscription = client.subscribe_handler(Arc::<Contacts>::clone(&contacts));
    // Use the SDK's serialized sync path. Let an in-progress baseline apply
    // finish even when the owner dismisses the picker.
    let report = client
        .resync_app_state_collection(WAPatchName::CriticalUnblockLow)
        .await
        .map_err(|_| ())?;
    drop(subscription);
    if !report.all_synced() {
        return Err(());
    }
    Ok(contacts.numbers(client).await)
}

impl Session {
    /// Request a snapshot of saved contacts with routable numbers.
    ///
    /// # Errors
    /// Returns an error if the operation is unavailable.
    pub fn load_contacts(&self) -> Result<(), Error> {
        self.send(Command::LoadContacts)
    }

    /// Return the contact snapshot once the worker has exited.
    pub fn contacts(&self) -> Option<Vec<(String, String)>> {
        if let Status::Contacts(rows) = &*self.status.borrow()
            && self.finished()
        {
            Some(rows.clone())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::test_support::CallFixture;

    #[test]
    fn keep_saved_phone_names_and_remove_deleted_contacts() {
        use whatsapp_rust::wacore::types::events::{ContactRemoved, ContactUpdate};
        use whatsapp_rust::waproto::whatsapp::sync_action_value::ContactAction;
        let contacts = Contacts::default();
        let jid = Jid::lid("12025550999");
        let mut action = ContactAction::default();
        action.first_name = Some("Chloé".to_owned());
        action.pn_jid = Some("12025550123@s.whatsapp.net".to_owned());
        let time = whatsapp_rust::time::now_utc();
        let update = ContactUpdate::builder()
            .jid(jid.clone())
            .timestamp(time)
            .action(Box::new(action))
            .from_full_sync(true)
            .build();
        contacts.handle_event(Arc::new(Event::ContactUpdate(update)));
        assert_eq!(
            contacts
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[&jid],
            ("Chloé".into(), Some(Jid::pn("12025550123")))
        );
        let removed = ContactRemoved::builder()
            .jid(jid)
            .timestamp(time)
            .from_full_sync(false)
            .build();
        contacts.handle_event(Arc::new(Event::ContactRemoved(removed)));
        assert!(
            contacts
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
    }

    #[tokio::test]
    async fn resolve_aliases_without_guessing_numbers() {
        let fixture = CallFixture::new().await.unwrap();
        fixture.cache_peer_phone("12025550123").await;
        let contacts = Contacts::default();
        contacts
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend([
                (fixture.peer().clone(), ("A".into(), None)),
                (Jid::lid("12025550999"), ("B".into(), None)),
                (
                    Jid::lid("12025550888"),
                    ("C".into(), Some(Jid::pn("12025550124"))),
                ),
                (Jid::pn("12025550125"), ("D".into(), None)),
            ]);
        assert_eq!(
            contacts.numbers(fixture.client()).await,
            vec![
                ("A".into(), "+12025550123".into()),
                ("C".into(), "+12025550124".into()),
                ("D".into(), "+12025550125".into()),
            ]
        );
        fixture.shutdown().await.unwrap();
    }
}
