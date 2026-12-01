//! A conversation the bot starts: Python's `create_personal_conversation`
//! and `create_channel_conversation`, as botbuilder 4.17 creates one.
//!
//! The parameters are posted to `v3/conversations` under the service URL,
//! in botbuilder's order: whether the conversation is a group, the bot, its
//! members or its first activity and channel, and the tenant (`tenantID`),
//! the configuration's unless given. The new conversation's id is the one
//! the connector answers; its reference is kept so that a send reaches it
//! at once.

use roomkit::ChannelError;
use roomkit_providers_client::delivery::{json_of, python_str};
use serde_json::{Map, Value, json};

use crate::connector::CallFailed;
use crate::provider::BotFrameworkTeams;
use crate::reference::raised;
use crate::send::{connector_url, refused_words};
use crate::store::Reference;

/// The statuses the connector answers a conversation it creates with.
const CREATED: [u16; 3] = [200, 201, 202];

/// The keywords of a conversation's creation: Python's `tenant_id=None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateConversationOptions {
    /// The Azure AD tenant the conversation is in: the configuration's
    /// unless given.
    pub tenant_id: Option<String>,
}

impl BotFrameworkTeams {
    /// Starts a one-to-one conversation with the user `user_id` at
    /// `service_url`, keeps its reference, and gives its id: Python's
    /// `create_personal_conversation`.
    ///
    /// # Errors
    ///
    /// What Python raises: a `RuntimeError` when the connector gives no id
    /// or the provider is closed, an `ErrorResponseException` for a
    /// refusal, the token's failure in its words.
    pub async fn create_personal_conversation(
        &self,
        service_url: &str,
        user_id: &str,
        options: CreateConversationOptions,
    ) -> Result<String, ChannelError> {
        let parameters = json!({
            "isGroup": false,
            "bot": {"id": self.config().app_id},
            "members": [{"id": user_id}],
            "tenantID": self.tenant_of(options),
        });
        let failed = format!("Failed to create personal conversation with user {user_id}");
        let store = self.conversation_store()?;
        let (id, reference) = self
            .created(service_url, &parameters, false, failed)
            .await?;
        store.save(&id, reference).await?;
        Ok(id)
    }

    /// The conversation [`create_personal_conversation`](Self::create_personal_conversation)
    /// starts, and its reference, not kept: for a binding whose store is
    /// its host's.
    ///
    /// # Errors
    ///
    /// As `create_personal_conversation`, but for a closed provider.
    #[doc(hidden)]
    pub async fn personal_conversation_created(
        &self,
        service_url: &str,
        user_id: &str,
        options: CreateConversationOptions,
    ) -> Result<(String, Reference), ChannelError> {
        let parameters = json!({
            "isGroup": false,
            "bot": {"id": self.config().app_id},
            "members": [{"id": user_id}],
            "tenantID": self.tenant_of(options),
        });
        let failed = format!("Failed to create personal conversation with user {user_id}");
        self.created(service_url, &parameters, false, failed).await
    }

    /// Starts a conversation in the Teams channel `channel_id` at
    /// `service_url`, keeps its reference, and gives its id: Python's
    /// `create_channel_conversation`.
    ///
    /// # Errors
    ///
    /// As [`create_personal_conversation`](Self::create_personal_conversation).
    pub async fn create_channel_conversation(
        &self,
        service_url: &str,
        channel_id: &str,
        options: CreateConversationOptions,
    ) -> Result<String, ChannelError> {
        let parameters = json!({
            "isGroup": true,
            "bot": {"id": self.config().app_id},
            "activity": {"type": "message", "text": ""},
            "channelData": {"channel": {"id": channel_id}},
            "tenantID": self.tenant_of(options),
        });
        let failed = format!("Failed to create conversation in channel {channel_id}");
        let store = self.conversation_store()?;
        let (id, reference) = self.created(service_url, &parameters, true, failed).await?;
        store.save(&id, reference).await?;
        Ok(id)
    }

    /// The conversation [`create_channel_conversation`](Self::create_channel_conversation)
    /// starts, and its reference, not kept: for a binding whose store is
    /// its host's.
    ///
    /// # Errors
    ///
    /// As `create_channel_conversation`, but for a closed provider.
    #[doc(hidden)]
    pub async fn channel_conversation_created(
        &self,
        service_url: &str,
        channel_id: &str,
        options: CreateConversationOptions,
    ) -> Result<(String, Reference), ChannelError> {
        let parameters = json!({
            "isGroup": true,
            "bot": {"id": self.config().app_id},
            "activity": {"type": "message", "text": ""},
            "channelData": {"channel": {"id": channel_id}},
            "tenantID": self.tenant_of(options),
        });
        let failed = format!("Failed to create conversation in channel {channel_id}");
        self.created(service_url, &parameters, true, failed).await
    }

    /// The tenant a creation names: the one given, unless empty, else the
    /// configuration's.
    fn tenant_of(&self, options: CreateConversationOptions) -> String {
        let given = options.tenant_id.filter(|tenant| !tenant.is_empty());
        given.unwrap_or_else(|| self.config().tenant_id.clone())
    }

    /// The conversation `parameters` create at `service_url`, and its
    /// reference; `failed`, the words of a creation that gives no id.
    async fn created(
        &self,
        service_url: &str,
        parameters: &Value,
        group: bool,
        failed: String,
    ) -> Result<(String, Reference), ChannelError> {
        let url = connector_url(service_url, "v3/conversations").map_err(CallFailed::raised)?;
        let answered = self.connector().called(&url, Some(parameters)).await;
        let answered = answered.map_err(CallFailed::raised)?;
        if !CREATED.contains(&answered.status) {
            return Err(raised("ErrorResponseException", refused_words(&answered)));
        }
        let id = json_of(&answered.body)
            .and_then(|answer| answer.get("id").cloned())
            .filter(|id| !id.is_null())
            .map(|id| python_str(&id))
            .filter(|id| !id.is_empty());
        let Some(id) = id else {
            return Err(raised("RuntimeError", failed));
        };
        let mut reference = Map::new();
        reference.insert("bot".to_owned(), json!({"id": self.config().app_id}));
        reference.insert(
            "conversation".to_owned(),
            json!({"isGroup": group, "id": id}),
        );
        reference.insert("channelId".to_owned(), Value::from("msteams"));
        reference.insert("serviceUrl".to_owned(), Value::from(service_url));
        Ok((id, reference))
    }
}
