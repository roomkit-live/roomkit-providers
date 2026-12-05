//! A change of an activity the provider sent, by the ids Teams gave it:
//! Python's `BotFrameworkTeamsProvider._change`, botbuilder's
//! `update_activity` and `delete_activity` as they reach the connector
//! (RFC §6.6, Appendix A.6). A change names the ids in its
//! `target_provider_message_ids`, which the kit reads from the delivery of
//! the message it changes.
//!
//! botbuilder continues the conversation on an activity of its own, as a
//! send does (`crate::send`). An edit is `PUT` to
//! `v3/conversations/{conversation}/activities/{id}`: the activity's id,
//! its address, its new text, and the continuation's id as its
//! `replyToId`, in botbuilder's order. A delete is a `DELETE` of each
//! activity at the same path, in order, with no body. Each is tried again
//! as urllib3 tries a request that may be sent twice.

use std::time::Instant;

use reqwest::Method;
use roomkit_core::model::{EventContent, ProviderResult};
use roomkit_providers_client::Answered;
use roomkit_providers_client::delivery::{failed, final_refusal, json_of, record_send_ms};
use serde_json::{Map, Value};

use crate::connector::CallFailed;
use crate::provider::{BotFrameworkTeams, NAME};
use crate::send::{Conversation, address, refused_words, taken_id};

/// The statuses the connector answers a delete it takes with.
const DELETED: [u16; 2] = [200, 202];

/// The connector's code for an activity it no longer holds ("Message
/// doesn't exist or it is deleted", Microsoft Teams' status codes from bot
/// conversational APIs): Python's `_ALREADY_DELETED`.
const ALREADY_DELETED: &str = "ActivityNotFoundInConversation";

/// How far a delete went: Python's `Deleting`, its `deleted` and its
/// `timed_out`.
#[derive(Default)]
struct Deletes {
    /// The activities the connector deleted.
    deleted: usize,
    /// Whether the delete of the first activity timed out.
    timed_out: bool,
}

/// What an edit or a delete asks of Teams.
pub(crate) enum Change<'a> {
    /// The one activity a text was sent as, rewritten with `text`.
    Update { id: &'a str, text: &'a str },
    /// Each activity, removed in order.
    Delete(&'a [String]),
    /// A change Teams cannot make: an edit naming no activity or several,
    /// or to anything but a text, or a delete naming none.
    Unsupported,
}

impl<'a> Change<'a> {
    /// The change `content` asks; `None` for a content that changes
    /// nothing.
    pub(crate) fn of(content: &'a EventContent) -> Option<Self> {
        if let EventContent::Delete(delete) = content {
            let ids = delete.target_provider_message_ids.as_deref();
            return Some(match ids.unwrap_or_default() {
                [] => Self::Unsupported,
                ids => Self::Delete(ids),
            });
        }
        let EventContent::Edit(edit) = content else {
            return None;
        };
        let ids = edit
            .target_provider_message_ids
            .as_deref()
            .unwrap_or_default();
        Some(match (edit.new_content.as_ref(), ids) {
            (EventContent::Text(text), [id]) => Self::Update {
                id,
                text: &text.body,
            },
            _ => Self::Unsupported,
        })
    }
}

impl BotFrameworkTeams {
    /// Makes `change` in the conversation `kept` refers to, a reference as
    /// the store keeps it: Python's `_change` once the store was read. A
    /// success names the first activity and is measured as a send is. Once
    /// one activity is deleted, a failure is final, as a retry would delete
    /// it again. An activity already deleted counts as deleted after a try
    /// that timed out (HITL 27ccc950), when this try of the change of
    /// `event_id` retries one whose delete in that conversation timed out,
    /// or when the connector
    /// was asked again after a read that timed out. A change Teams cannot
    /// make is refused with `unsupported_change`.
    pub(crate) async fn changed(
        &self,
        kept: &Map<String, Value>,
        change: Change<'_>,
        event_id: &str,
    ) -> ProviderResult {
        let (first, ids) = match change {
            Change::Unsupported => return final_refusal("unsupported_change"),
            Change::Update { id, .. } => (id, &[][..]),
            Change::Delete(ids) => (ids.first().map_or("", String::as_str), ids),
        };
        // botbuilder draws the id of the activity it continues the
        // conversation on, whatever the turn does with it.
        let replied = self.continuation_id();
        let started = Instant::now();
        let mut deletes = Deletes::default();
        let outcome = match (Conversation::of(kept), change) {
            (Err(failure), _) => Err(failure),
            (Ok(at), Change::Update { id, text }) => self.updated(&at, id, text, &replied).await,
            (Ok(at), _) => {
                let retried = self.timed_out.retried(&at.id, event_id);
                let outcome = self.deleted(&at, ids, retried, &mut deletes).await;
                if deletes.timed_out {
                    self.timed_out.timed_out(&at.id, event_id);
                }
                outcome
            }
        };
        let Err(CallFailed { words, .. }) = outcome else {
            record_send_ms(NAME, started);
            let mut result = ProviderResult::new(true);
            result.provider_message_id = Some(first.to_owned());
            return result;
        };
        let mut result = failed(words);
        if deletes.deleted > 0 {
            result
                .metadata
                .insert("retryable".to_owned(), Value::Bool(false));
        }
        result
    }

    /// `PUT`s the activity `id` of the conversation `at`, rewritten with
    /// `text`, answering `replied`: botbuilder's `update_activity`.
    async fn updated(
        &self,
        at: &Conversation,
        id: &str,
        text: &str,
        replied: &str,
    ) -> Result<(), CallFailed> {
        let url = at.activity_url(id)?;
        let mut activity = Map::new();
        activity.insert("type".to_owned(), Value::from("message"));
        activity.insert("id".to_owned(), Value::from(id));
        address(&mut activity, &at.reference);
        activity.insert("text".to_owned(), Value::from(text));
        activity.insert("replyToId".to_owned(), Value::from(replied));
        let activity = Value::Object(activity);
        let connector = self.connector();
        let answer = connector.called_as(Method::PUT, &url, Some(&activity));
        taken_id(&answer.await?.answered).map(|_| ())
    }

    /// `DELETE`s each activity `ids` of the conversation `at`, in order,
    /// `deletes` counting those the connector took: botbuilder's
    /// `delete_activity`, once for each. An activity the connector no
    /// longer holds counts as deleted after a try that timed out: the first
    /// when `retried` says this try retries one whose delete timed out, any
    /// when the connector was asked again after a read that timed out.
    async fn deleted(
        &self,
        at: &Conversation,
        ids: &[String],
        retried: bool,
        deletes: &mut Deletes,
    ) -> Result<(), CallFailed> {
        for id in ids {
            let url = at.activity_url(id)?;
            let asked = self.connector().called_as(Method::DELETE, &url, None);
            let answer = asked.await.inspect_err(|failure| {
                deletes.timed_out = deletes.deleted == 0 && failure.timed_out;
            })?;
            if let Err(refused) = gone(&answer.answered) {
                let after_a_timeout = (retried && deletes.deleted == 0) || answer.after_a_timeout;
                if !(after_a_timeout && already_deleted(&answer.answered)) {
                    return Err(refused);
                }
            }
            deletes.deleted += 1;
        }
        Ok(())
    }
}

/// Whether `answered` is the connector's answer to an activity it no longer
/// holds, by its error's code: Python's `_code_of`.
fn already_deleted(answered: &Answered) -> bool {
    let error = json_of(&answered.body).and_then(|body| body.get("error").cloned());
    let code = error.as_ref().and_then(|error| error.get("code"));
    code.and_then(Value::as_str) == Some(ALREADY_DELETED)
}

/// Whether the connector took a delete, as msrest reads its answer; its
/// refusal in msrest's words.
fn gone(answered: &Answered) -> Result<(), CallFailed> {
    if DELETED.contains(&answered.status) {
        return Ok(());
    }
    Err(CallFailed::of(
        "ErrorResponseException",
        refused_words(answered),
    ))
}
