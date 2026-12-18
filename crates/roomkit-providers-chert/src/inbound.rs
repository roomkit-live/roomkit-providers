//! Chert reads, kept on the same credential scope and origin as sends.

use super::{ChertIMessage, Line, nonempty, receipt, suffix};
use reqwest::{
    Url,
    header::{ACCEPT, HeaderValue},
};
use roomkit_core::model::{ChannelId, InboundMessage, ProviderResult, TextContent};
use roomkit_providers_client::{Call, stream::Streamed};
use serde_json::Value;

/// Read errors never include credentials, request bodies or contact data.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum ReadError {
    /// The line does not offer this operation.
    #[error("This operation is unavailable on this Chert line")]
    WrongLine,
    /// The caller supplied an invalid identifier.
    #[error("Invalid Chert message identifier")]
    InvalidId,
    /// A webhook failed authentication.
    #[error("Invalid Chert webhook signature")]
    Signature,
    /// The server refused the read.
    #[error("Chert HTTP {0}")]
    Http(u16),
    /// The response did not match the documented format.
    #[error("Invalid Chert response")]
    InvalidResponse,
    /// No complete answer arrived.
    #[error("Chert connection failed")]
    Connection,
    /// A stream terminated without the expected TTL cursor.
    #[error("Unexpected end of Chert event stream")]
    UnexpectedEnd,
}

fn message(
    channel: &ChannelId,
    author: &str,
    chat: &str,
    text: &str,
    id: &str,
    key: &str,
    raw: &Value,
) -> Option<InboundMessage> {
    let mut inbound = InboundMessage::new(channel.clone(), author, TextContent::new(text));
    inbound.external_id = Some(id.to_owned());
    inbound.provider_message_id = Some(id.to_owned());
    inbound.idempotency_key = Some(key.to_owned());
    inbound.metadata.insert("chat_id".into(), chat.into());
    inbound.raw_payload.clone_from(raw.as_object()?);
    Some(inbound)
}

fn dedicated(event: &Value, tenant: &str, channel: &ChannelId) -> Option<InboundMessage> {
    if nonempty(event, "partner_id")? != tenant
        || nonempty(event, "event_type")? != "message.received"
    {
        return None;
    }
    let data = event.get("data")?;
    let chat = data.get("chat")?;
    let item = data.get("message")?;
    let sender = item.get("sender_handle")?;
    if chat.get("is_group")?.as_bool()?
        || nonempty(item, "direction")? != "inbound"
        || sender.get("is_me")?.as_bool()?
    {
        return None;
    }
    let text = item
        .get("parts")?
        .as_array()?
        .iter()
        .filter(|p| nonempty(p, "type") == Some("text"))
        .filter_map(|p| nonempty(p, "value"))
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return None;
    }
    message(
        channel,
        nonempty(sender, "handle")?,
        nonempty(chat, "id")?,
        &text,
        nonempty(item, "id")?,
        nonempty(event, "event_id")?,
        event,
    )
}

fn masked_suffix(mask: &str) -> Option<&str> {
    let last = suffix(mask)?;
    let before = mask.strip_suffix(last)?;
    (last.bytes().all(|b| b.is_ascii_digit()) && !before.ends_with(|c: char| c.is_ascii_digit()))
        .then_some(last)
}

impl ChertIMessage {
    fn tenant(&self) -> Result<&str, ReadError> {
        if let Line::Dedicated { tenant, .. } = &self.line {
            Ok(tenant)
        } else {
            Err(ReadError::WrongLine)
        }
    }

    async fn get(&self, url: &Url) -> Result<Value, ReadError> {
        let call = Call {
            url,
            headers: &self.headers,
            body: None,
            token: None,
        };
        let response = self
            .client
            .answer(call)
            .await
            .map_err(|_| ReadError::Connection)?;
        if !(200..300).contains(&response.status) {
            return Err(ReadError::Http(response.status));
        }
        serde_json::from_slice(&response.body).map_err(|_| ReadError::InvalidResponse)
    }

    /// Read Shared texts for this line, oldest first. Deduplicate by message ID.
    ///
    /// # Errors
    /// On the wrong line type, a failed read, or an invalid window.
    pub async fn inbox(&self, channel: &ChannelId) -> Result<Vec<InboundMessage>, ReadError> {
        let Line::Shared { id, contacts } = &self.line else {
            return Err(ReadError::WrongLine);
        };
        let line = id.to_string();
        let window = self.get(&self.base).await?;
        let items = window
            .pointer("/data/items")
            .and_then(Value::as_array)
            .ok_or(ReadError::InvalidResponse)?;
        Ok(items
            .iter()
            .rev()
            .filter_map(|item| {
                if nonempty(item, "direction")? != "inbound" || nonempty(item, "line_id")? != line {
                    return None;
                }
                let last = masked_suffix(nonempty(item, "masked_recipient")?)?;
                let (alias, _) = contacts
                    .iter()
                    .find(|(_, phone)| suffix(phone) == Some(last))?;
                let id = nonempty(item, "id")?;
                message(channel, alias, alias, nonempty(item, "text")?, id, id, item)
            })
            .collect())
    }

    /// Reconcile a Dedicated receipt without sending another message.
    ///
    /// # Errors
    /// On a Shared line, invalid message ID or read failure.
    pub async fn message_status(&self, id: &str) -> Result<ProviderResult, ReadError> {
        self.tenant()?;
        let url = self
            .path("messages", id, None)
            .ok_or(ReadError::InvalidId)?;
        Ok(receipt(&self.get(&url).await?))
    }

    /// Authenticate raw webhook bytes before parsing any sender or chat.
    /// Ignore unrelated events, groups, outbound echoes and media-only texts.
    ///
    /// # Errors
    /// On a Shared line, unsigned or stale requests, or invalid JSON.
    pub fn webhook(
        &self,
        payload: &[u8],
        signature: &str,
        channel: &ChannelId,
    ) -> Result<Option<InboundMessage>, ReadError> {
        let tenant = self.tenant()?;
        if !self.verify_signature(payload, signature) {
            return Err(ReadError::Signature);
        }
        let event = serde_json::from_slice(payload).map_err(|_| ReadError::InvalidResponse)?;
        Ok(dedicated(&event, tenant, channel))
    }

    /// Create a Dedicated event reader. The first read opens the connection.
    ///
    /// # Errors
    /// Shared lines require inbox polling.
    pub fn events(
        &self,
        channel: ChannelId,
        since: Option<String>,
    ) -> Result<ChertEvents, ReadError> {
        self.tenant()?;
        Ok(ChertEvents {
            provider: self.clone(),
            channel,
            since,
            open: None,
        })
    }
}

/// A single consumer of the Chert SSE feed. Drop it to close the connection.
pub struct ChertEvents {
    provider: ChertIMessage,
    channel: ChannelId,
    since: Option<String>,
    open: Option<Streamed>,
}

impl std::fmt::Debug for ChertEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChertEvents").finish_non_exhaustive()
    }
}

impl ChertEvents {
    async fn connect(&self) -> Result<Streamed, ReadError> {
        let mut url = self
            .provider
            .base
            .join("events/stream")
            .map_err(|_| ReadError::InvalidResponse)?;
        if let Some(cursor) = self.since.as_deref().filter(|s| !s.is_empty()) {
            url.query_pairs_mut().append_pair("since", cursor);
        }
        let mut headers = self.provider.headers.clone();
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let call = Call {
            url: &url,
            headers: &headers,
            body: None,
            token: None,
        };
        self.provider
            .client
            .stream(call)
            .await
            .map_err(|_| ReadError::Connection)
    }

    /// Wait for the next inbound text. Resume only after a server TTL close.
    ///
    /// # Errors
    /// A missing cursor, unexpected EOF, invalid event or transport failure.
    pub async fn next(&mut self) -> Result<InboundMessage, ReadError> {
        loop {
            if self.open.is_none() {
                self.open = Some(self.connect().await?);
            }
            let stream = self.open.as_mut().ok_or(ReadError::Connection)?;
            let raw = stream
                .next()
                .await
                .map_err(|_| ReadError::Connection)?
                .ok_or(ReadError::UnexpectedEnd)?;
            let frame: Value =
                serde_json::from_str(&raw).map_err(|_| ReadError::InvalidResponse)?;
            if nonempty(&frame, "reason") == Some("ttl_reached") {
                let cursor = nonempty(&frame, "reconnect_with_since")
                    .filter(|s| Some(*s) != self.since.as_deref())
                    .ok_or(ReadError::InvalidResponse)?;
                self.since = Some(cursor.into());
                self.open = None;
            } else if let Some(payload) = frame.get("payload")
                && let Some(inbound) = dedicated(payload, self.provider.tenant()?, &self.channel)
            {
                return Ok(inbound);
            }
        }
    }
}
