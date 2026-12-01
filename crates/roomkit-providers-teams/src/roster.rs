//! The roster of the conversation an activity came from: Python's
//! `get_member` and `list_members`, as botbuilder's `TeamsInfo` reads it.
//!
//! A member is asked of the activity's conversation
//! (`v3/conversations/{conversation}/members/{member}`); the pages of the
//! roster, of the activity's team when its `channelData` names one, else
//! of its conversation (`v3/conversations/{id}/pagedmembers`, then with
//! the `continuationToken` the last page gave). The activity is read as
//! botbuilder reads it, what it cannot read refused. A call that fails
//! gives no member, or the members read before it, as Python's logs and
//! carries on.

use roomkit::ChannelError;
use roomkit_providers_client::delivery::{json_of, python_str};
use serde_json::{Map, Value};

use crate::member::{TeamsMember, member_of};
use crate::provider::BotFrameworkTeams;
use crate::reference::read_activity;
use crate::send::{connector_url, quote};

/// The keywords of [`BotFrameworkTeams::list_members`]: Python's
/// `max_count=None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListMembersOptions {
    /// The most members to give: every page is read unless given.
    pub max_count: Option<usize>,
}

/// Where an activity's roster is asked.
struct Roster {
    service_url: String,
    conversation: String,
    /// The team the activity names, else none: botbuilder's `get_team_id`,
    /// or why it fails.
    team: Result<Option<String>, ()>,
}

impl BotFrameworkTeams {
    /// The member `member_id` of the conversation `activity` came from, an
    /// activity the bot received as the request body's JSON: Python's
    /// `get_member`. None when the roster has none or the call fails.
    ///
    /// # Errors
    ///
    /// What Python raises of an activity botbuilder cannot read, or of a
    /// closed provider.
    pub async fn get_member(
        &self,
        activity: &Map<String, Value>,
        member_id: &str,
    ) -> Result<Option<TeamsMember>, ChannelError> {
        let roster = self.roster_of(activity)?;
        if roster.team.is_err() || roster.conversation.is_empty() || member_id.is_empty() {
            return Ok(None);
        }
        let path = format!(
            "v3/conversations/{}/members/{}",
            quote(&roster.conversation),
            quote(member_id)
        );
        Ok(self
            .asked(&roster.service_url, &path)
            .await
            .and_then(|account| {
                let Value::Object(account) = account else {
                    return None;
                };
                Some(member_of(&account))
            }))
    }

    /// The members of the conversation `activity` came from, page by page,
    /// `options.max_count` at most: Python's `list_members`. When a page
    /// fails, those read before it.
    ///
    /// # Errors
    ///
    /// As [`get_member`](Self::get_member).
    pub async fn list_members(
        &self,
        activity: &Map<String, Value>,
        options: ListMembersOptions,
    ) -> Result<Vec<TeamsMember>, ChannelError> {
        let roster = self.roster_of(activity)?;
        let mut members = Vec::new();
        let Ok(team) = roster.team else {
            return Ok(members);
        };
        let of = team.unwrap_or(roster.conversation);
        if of.is_empty() {
            return Ok(members);
        }
        let mut continuation: Option<String> = None;
        loop {
            let pages = format!("v3/conversations/{}/pagedmembers", quote(&of));
            let path = match &continuation {
                Some(token) => format!("{pages}?continuationToken={}", quote(token)),
                None => pages,
            };
            let Some(page) = self.asked(&roster.service_url, &path).await else {
                return Ok(members);
            };
            let Some(accounts) = accounts_of(&page) else {
                return Ok(members);
            };
            for account in accounts {
                members.push(member_of(account));
                if options.max_count.is_some_and(|most| members.len() >= most) {
                    return Ok(members);
                }
            }
            continuation = page
                .get("continuationToken")
                .filter(|token| !token.is_null())
                .map(python_str);
            if continuation.as_deref().is_none_or(str::is_empty) {
                return Ok(members);
            }
        }
    }

    /// Where `activity`'s roster is asked, read as botbuilder reads it.
    fn roster_of(&self, activity: &Map<String, Value>) -> Result<Roster, ChannelError> {
        self.conversation_store()?;
        let read = read_activity(activity)?;
        Ok(Roster {
            service_url: read.service_url.unwrap_or_default(),
            conversation: read.conversation_id.unwrap_or_default(),
            team: team_of(activity),
        })
    }

    /// What the connector answers a `GET` of `path` with a status of 200, as
    /// JSON; none for anything else.
    async fn asked(&self, service_url: &str, path: &str) -> Option<Value> {
        let url = connector_url(service_url, path).ok()?;
        let answered = self.connector().called(&url, None).await.ok()?;
        (answered.status == 200)
            .then(|| json_of(&answered.body))
            .flatten()
    }
}

/// The accounts of a page, as msrest reads a `TeamsPagedMembersResult`:
/// none for a page it cannot read.
fn accounts_of(page: &Value) -> Option<Vec<&Map<String, Value>>> {
    let page = page.as_object()?;
    match page.get("members") {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(accounts)) => accounts.iter().map(Value::as_object).collect(),
        Some(_) => None,
    }
}

/// The team the activity names: botbuilder's `get_team_id`, which reads
/// `channelData.team.id` of the activity's channel data as it came, or
/// fails where Python raises (no channel data, a team that is no object, a
/// team without an id).
fn team_of(activity: &Map<String, Value>) -> Result<Option<String>, ()> {
    let Some(Value::Object(data)) = activity.get("channelData") else {
        return Err(());
    };
    let team = data.get("team").filter(|team| crate::python::truthy(team));
    let Some(team) = team else {
        return Ok(None);
    };
    let Value::Object(team) = team else {
        return Err(());
    };
    let id = team.get("id").ok_or(())?;
    if !crate::python::truthy(id) {
        return Ok(None);
    }
    Ok(Some(python_str(id)))
}
