//! On-demand group directory. Listing names never requests the member lists.
use std::fmt;

use whatsapp_rust::{
    features::{self, GroupHierarchy},
    prelude::{Client, Jid},
};

use crate::{Command, Error, Session, Status, address};

/// One entry in the linked account's group directory.
#[derive(Clone)]
pub struct Group {
    /// Full group address, including the `@g.us` suffix.
    pub jid: String,
    /// Subject, when present. Never use it to address a group.
    pub name: Option<String>,
    /// Total membership reported by the server, when available.
    pub size: Option<u32>,
    /// Whether this is a community parent rather than an ordinary chat.
    pub is_community: bool,
}

/// A member identified by the address supplied by the group.
#[derive(Clone)]
pub struct GroupParticipant {
    /// Bare participant address. A LID is kept as a LID.
    pub jid: String,
    /// Whether the member is an administrator, including a super administrator.
    pub is_admin: bool,
    /// Whether the member is a super administrator.
    pub is_super_admin: bool,
}

/// A single group's details, fetched separately from the directory.
#[derive(Clone)]
pub struct GroupMetadata {
    /// Directory information from the same response.
    pub group: Group,
    /// Optional group description.
    pub description: Option<String>,
    /// Whether only administrators may send messages.
    pub is_announcement: bool,
    /// Members returned by the server. This can be a partial list.
    pub participants: Vec<GroupParticipant>,
}

impl fmt::Debug for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Group")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for GroupParticipant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupParticipant").finish_non_exhaustive()
    }
}

impl fmt::Debug for GroupMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupMetadata")
            .field("group", &self.group)
            .finish_non_exhaustive()
    }
}

pub(super) async fn list(client: &Client) -> Result<Vec<Group>, ()> {
    let rows = client.groups().list_participating().await.map_err(|_| ())?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let jid = row.id.to_string();
            (address::group_address(&jid).as_ref() == Some(&row.id)).then_some(Group {
                jid,
                name: row.subject,
                size: row.participant_count,
                is_community: matches!(row.hierarchy, GroupHierarchy::Community),
            })
        })
        .collect())
}

pub(super) async fn metadata(client: &Client, jid: &Jid) -> Result<GroupMetadata, ()> {
    let row = client.groups().fetch_metadata(jid).await.map_err(|_| ())?;
    group_details(row, jid)
}

fn group_details(row: features::GroupMetadata, jid: &Jid) -> Result<GroupMetadata, ()> {
    if row.id != *jid {
        return Err(());
    }
    let is_community = matches!(row.hierarchy(), GroupHierarchy::Community);
    let participants = row
        .participants
        .into_iter()
        .filter_map(|member| {
            let jid = member.jid.to_non_ad().to_string();
            address::user_address(&jid)?;
            Some(GroupParticipant {
                jid,
                is_admin: member.is_admin(),
                is_super_admin: member.is_super_admin(),
            })
        })
        .collect();
    Ok(GroupMetadata {
        group: Group {
            jid: jid.to_string(),
            name: row.subject,
            size: row.participant_count,
            is_community,
        },
        description: row.description,
        is_announcement: row.is_announcement,
        participants,
    })
}

impl Session {
    /// Request the group directory on a restored session or borrowed line.
    ///
    /// # Errors
    /// Returns an error if the line is unavailable.
    pub fn list_groups(&self) -> Result<(), Error> {
        self.send(Command::ListGroups)
    }

    /// Read the group directory after the operation finishes.
    pub fn groups(&self) -> Option<Vec<Group>> {
        if let Status::Groups(rows) = &*self.status.borrow()
            && self.finished()
        {
            return Some(rows.clone());
        }
        None
    }

    /// Request details for a single group on a restored session or borrowed line.
    ///
    /// # Errors
    /// Returns an error for an invalid group JID or an unavailable line.
    pub fn load_group_metadata(&self, jid: &str) -> Result<(), Error> {
        let group = address::group_address(jid).ok_or(Error::Invalid("Invalid WhatsApp group"))?;
        self.send(Command::GroupMetadata(group))
    }

    /// Read the requested group details after the operation finishes.
    pub fn group_metadata(&self) -> Option<GroupMetadata> {
        if let Status::GroupMetadata(group) = &*self.status.borrow()
            && self.finished()
        {
            return Some(group.clone());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextOptions, status::finish, text};
    use std::{sync::Arc, time::Duration};
    use tokio::{task::yield_now, time::timeout};
    use tokio_util::sync::CancellationToken;
    use whatsapp_rust::test_support::CallFixture;

    #[test]
    fn group_details_preserve_partial_membership_and_hide_identifiers_in_debug() {
        let jid = Jid::group("123-456");
        let mut row = features::GroupMetadata::new(jid.clone());
        row.subject = Some("Montréal".into());
        row.is_announcement = true;
        row.participant_count = Some(50);
        let mut owner = features::GroupParticipant::new(Jid::lid("111111111111111"));
        owner.phone_number = Some(Jid::pn("15550002222"));
        owner.participant_type = features::ParticipantType::SuperAdmin;
        let member = features::GroupParticipant::new(Jid::pn("15550003333"));
        row.participants = vec![owner, member, features::GroupParticipant::new(jid.clone())];
        assert!(group_details(row.clone(), &Jid::group("999")).is_err());
        let details = group_details(row, &jid).unwrap();
        assert_eq!(details.group.name.as_deref(), Some("Montréal"));
        assert_eq!(details.group.size, Some(50));
        assert!(details.is_announcement);
        assert_eq!(details.participants.len(), 2);
        let first = &details.participants[0];
        assert_eq!(first.jid, "111111111111111@lid");
        assert!(first.is_admin && first.is_super_admin);
        assert!(!details.participants[1].is_admin);
        assert_eq!(details.participants[1].jid, "15550003333@s.whatsapp.net");
        let debug = format!("{details:?} {first:?}");
        assert!(!debug.contains("Montréal") && !debug.contains('@'));

        let (session, worker) = Session::channels(true, CancellationToken::new());
        worker.status.send_replace(Status::GroupMetadata(details));
        assert!(session.group_metadata().is_none());
        finish(&worker.status, Ok(()));
        drop(worker);
        assert_eq!(session.state(), "group_metadata");
        assert_eq!(session.group_metadata().unwrap().group.jid, "123-456@g.us");
    }

    #[test]
    fn empty_directory_is_distinct_from_a_failed_lookup() {
        for success in [false, true] {
            let (session, worker) = Session::channels(true, CancellationToken::new());
            worker.status.send_replace(Status::Groups(vec![]));
            assert!(session.groups().is_none());
            finish(&worker.status, if success { Ok(()) } else { Err(()) });
            drop(worker);
            assert_eq!(session.groups().is_some_and(|g| g.is_empty()), success);
            assert_eq!(session.state(), if success { "groups" } else { "failed" });
        }
    }

    #[tokio::test]
    async fn group_queries_borrow_the_connection_and_survive_a_server_refusal() {
        let fixture = CallFixture::new().await.unwrap();
        let stop = CancellationToken::new();
        let (mut session, mut worker) = Session::channels(false, stop.clone());
        let (endpoint, service) = text::open(TextOptions::default());
        service.register(fixture.client());
        session.text = Some(endpoint);
        worker.text = Some(service);
        let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
        let exercise = async {
            while session.state() != "ready" {
                yield_now().await;
            }
            for details in [false, true] {
                let line = session.open_line().unwrap();
                while line.state() == "connecting" {
                    yield_now().await;
                }
                for invalid in ["15550002222@s.whatsapp.net", "1@lid", "1:2@g.us", "1-@g.us"] {
                    assert!(matches!(
                        line.load_group_metadata(invalid),
                        Err(Error::Invalid(_))
                    ));
                }
                if details {
                    line.load_group_metadata("123-456@g.us").unwrap();
                } else {
                    line.list_groups().unwrap();
                }
                // The synthetic call server refuses group IQs with a 503.
                while !line.finished() {
                    yield_now().await;
                }
                assert!(line.groups().is_none() && line.group_metadata().is_none());
                assert!(line.failure().is_some());
                assert_eq!(session.state(), "ready");
            }
            session.close();
        };
        let (result, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(drive, exercise)
        })
        .await
        .unwrap();
        result.unwrap();
        assert!(fixture.outgoing_stanzas().unwrap().iter().any(|node| {
            node.as_node_ref()
                .get_optional_child("participating")
                .is_some_and(|q| {
                    q.get_optional_child("participants").is_none()
                        && q.get_optional_child("description").is_none()
                })
        }));
        fixture.shutdown().await.unwrap();
    }
}
