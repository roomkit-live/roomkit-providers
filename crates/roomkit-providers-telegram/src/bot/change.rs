//! How the Telegram Bot provider changes a message it sent, by the ids
//! Telegram gave it: Python's `TelegramBotProvider._change` and `_delete`
//! (RFC §6.6, Appendix A.13). A change names them in its
//! `target_provider_message_ids`, which the kit reads from the delivery of
//! the message it changes.

use roomkit_core::model::{DeleteContent, EditContent, EventContent, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery;
use serde_json::{Value, json};

use super::TelegramBot;
use super::send::entities_json;
use crate::api::set;
use crate::render;

/// The most messages one `deleteMessages` call takes: Python's
/// `_DELETE_BATCH`.
const DELETE_BATCH: usize = 100;

/// What Telegram's Bot API server answers an edit to the text the message
/// holds (tdlib/telegram-bot-api, `Client.cpp`, `MESSAGE_NOT_MODIFIED`):
/// Python's `_NOT_MODIFIED`.
const NOT_MODIFIED: &str = "Bad Request: message is not modified";

/// What it answers a delete of a message it cannot find, the check of
/// "message to delete": Python's `_NOT_FOUND`. `deleteMessages` skips a
/// message it cannot find.
const NOT_FOUND: &str = "Bad Request: message to delete not found";

impl TelegramBot {
    /// Python's `_retried_change`: the edit or the delete `event` holds,
    /// made ([`edited`](Self::edited), [`deleted`](Self::deleted)) in chat
    /// `to`. When this try retries one to that chat that timed out,
    /// Telegram's answer to a change already made is its success (HITL
    /// 27ccc950).
    pub(super) async fn retried_change(&self, to: &str, event: &RoomEvent) -> ProviderResult {
        let id = event.id.as_str();
        let retried = self.timed_out.retried(to, id);
        let (result, ids, edit) = if let EventContent::Edit(edit) = &event.content {
            let ids = edit.target_provider_message_ids.as_deref();
            (self.edited(to, edit).await, ids, true)
        } else if let EventContent::Delete(delete) = &event.content {
            let ids = delete.target_provider_message_ids.as_deref();
            (self.deleted(to, delete).await, ids, false)
        } else {
            return delivery::final_refusal("unsupported_change");
        };
        let ids = ids.unwrap_or_default();
        if result.error.as_deref() == Some("timeout") {
            self.timed_out.timed_out(to, id);
        } else if retried && already_made(edit, ids, &result) {
            let mut made = ProviderResult::new(true);
            made.provider_message_id = ids.first().cloned();
            return made;
        }
        result
    }

    /// Python's `_change` for an edit: the one message a text was sent as
    /// rewritten with the new text, rendered as a message is,
    /// `editMessageText`. An edit naming no message or several, or to
    /// anything but a text, is refused with `unsupported_change`.
    pub(super) async fn edited(&self, to: &str, edit: &EditContent) -> ProviderResult {
        let ids = edit
            .target_provider_message_ids
            .as_deref()
            .unwrap_or_default();
        let (EventContent::Text(text), [id]) = (edit.new_content.as_ref(), ids) else {
            return delivery::final_refusal("unsupported_change");
        };
        let (rendered, entities) = render::convert(&text.body);
        let mut payload = json!({"chat_id": to, "message_id": message_id(id), "text": rendered});
        if !entities.is_empty() {
            set(&mut payload, "entities", entities_json(&entities));
        }
        self.api_call("editMessageText", payload).await
    }

    /// Python's `_change` for a delete, then `_delete`: every message
    /// `delete` names removed, with `deleteMessage` for one, with
    /// `deleteMessages` by a hundred for several, the first's id naming the
    /// result. The first refusal is the result: `deleteMessages` skips a
    /// message Telegram cannot find, so a retry deletes what is left. A
    /// delete naming no message is refused with `unsupported_change`.
    pub(super) async fn deleted(&self, to: &str, delete: &DeleteContent) -> ProviderResult {
        let ids = delete
            .target_provider_message_ids
            .as_deref()
            .unwrap_or_default();
        let calls = match ids {
            [] => return delivery::final_refusal("unsupported_change"),
            [id] => vec![(
                "deleteMessage",
                json!({"chat_id": to, "message_id": message_id(id)}),
            )],
            several => several
                .chunks(DELETE_BATCH)
                .map(|batch| {
                    let batch: Vec<Value> = batch.iter().map(|id| message_id(id)).collect();
                    (
                        "deleteMessages",
                        json!({"chat_id": to, "message_ids": batch}),
                    )
                })
                .collect(),
        };
        for (method, payload) in calls {
            let result = self.api_call(method, payload).await;
            if !result.success {
                return result;
            }
        }
        let mut result = ProviderResult::new(true);
        result.provider_message_id = ids.first().cloned();
        result
    }
}

/// Whether `result` is Telegram's answer to a change already made: an
/// edit's "message is not modified", a delete of one message's "message to
/// delete not found": Python's `_already_made`.
fn already_made(edit: bool, ids: &[String], result: &ProviderResult) -> bool {
    if result.error.as_deref() != Some("telegram_400") {
        return false;
    }
    let Some(Value::String(description)) = result.metadata.get("description") else {
        return false;
    };
    if edit {
        return description.starts_with(NOT_MODIFIED);
    }
    ids.len() == 1 && description == NOT_FOUND
}

/// A message id as the Bot API takes it, an integer, from the text the
/// delivery kept: Python's `_message_id`. Any other text is handed on as it
/// is, a number of other digits than ASCII's or past 64 bits among them,
/// which Python reads as an integer and Telegram never gives.
fn message_id(id: &str) -> Value {
    let digits = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    match id.parse::<u64>() {
        Ok(number) if digits => Value::from(number),
        _ => Value::from(id),
    }
}
