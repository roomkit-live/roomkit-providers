//! How the Telegram Bot provider changes a message it sent, by the ids
//! Telegram gave it: Python's `TelegramBotProvider._change` and `_delete`
//! (RFC §6.6, Appendix A.13). A change names them in its
//! `target_provider_message_ids`, which the kit reads from the delivery of
//! the message it changes.

use roomkit_core::model::{DeleteContent, EditContent, EventContent, ProviderResult};
use roomkit_providers_client::delivery;
use serde_json::{Value, json};

use super::TelegramBot;
use super::send::entities_json;
use crate::api::set;
use crate::render;

/// The most messages one `deleteMessages` call takes: Python's
/// `_DELETE_BATCH`.
const DELETE_BATCH: usize = 100;

impl TelegramBot {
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
