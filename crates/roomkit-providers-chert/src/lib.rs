//! Chert one-to-one iMessage delivery (RFC Appendix A.19).
//! Project and Dedicated credentials have separate, fixed origins.

#[cfg(roomkit_imessage)]
mod channel;
mod inbound;
pub use inbound::{ChertEvents, ReadError};

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Url;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use ring::{digest, hmac};
use roomkit_core::model::{EventContent, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::final_refusal;
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Failure, Settings, Timeouts, tried_again};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone)]
enum Line {
    Dedicated {
        tenant: String,
        signing: Option<hmac::Key>,
    },
    Shared {
        id: Uuid,
        contacts: HashMap<String, String>,
    },
}

/// Send text to an existing Dedicated chat or a known Shared contact.
#[derive(Clone)]
pub struct ChertIMessage {
    line: Line,
    base: Url,
    headers: HeaderMap,
    client: Client,
}

impl fmt::Debug for ChertIMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChertIMessage").finish_non_exhaustive()
    }
}

fn seconds(value: f64) -> Result<Duration, Failure> {
    Duration::try_from_secs_f64(value).map_err(|_| Failure::unbuilt("invalid Chert timeout"))
}

fn credential(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())
}

fn dedicated_secret(key: &str) -> bool {
    credential(key) && !key.starts_with("ftk_") && !key.starts_with("ftu_")
}

fn header(value: &str) -> Result<HeaderValue, Failure> {
    HeaderValue::from_str(value).map_err(|_| Failure::unbuilt("invalid Chert header"))
}

fn phone_number(value: &str) -> bool {
    value.strip_prefix('+').is_some_and(|digits| {
        (7..=15).contains(&digits.len())
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn suffix(phone: &str) -> Option<&str> {
    phone.get(phone.len().checked_sub(4)?..)
}

fn valid_roster(contacts: &HashMap<String, String>) -> bool {
    let mut suffixes = HashSet::new();
    !contacts.is_empty()
        && contacts.iter().all(|(alias, phone)| {
            !alias.trim().is_empty() && phone_number(phone) && suffixes.insert(suffix(phone))
        })
}

impl ChertIMessage {
    /// Build a Dedicated sender with a separate optional webhook secret.
    ///
    /// # Errors
    /// Rejects invalid credentials, tenant, timeouts or client setup.
    pub fn dedicated(
        tenant: &str,
        secret: &str,
        webhook: Option<&str>,
        timeout: f64,
        connect_timeout: f64,
    ) -> Result<Self, Failure> {
        if tenant.is_empty()
            || !tenant
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !dedicated_secret(secret)
            || webhook.is_some_and(|key| !dedicated_secret(key))
        {
            return Err(Failure::unbuilt("invalid Dedicated Chert credentials"));
        }
        let mut headers = HeaderMap::new();
        headers.insert("x-chert-tenant", header(tenant)?);
        let signing = webhook.map(|s| hmac::Key::new(hmac::HMAC_SHA256, s.as_bytes()));
        Self::build(
            Line::Dedicated {
                tenant: tenant.to_owned(),
                signing,
            },
            "https://console.chert.dev/api/v1/",
            headers,
            secret,
            timeout,
            connect_timeout,
        )
    }

    /// Bind a project key to one Shared line and its verified contact roster.
    ///
    /// # Errors
    /// Rejects invalid project keys, phones, duplicate suffixes and client setup errors.
    pub fn shared(
        project: Uuid,
        line: Uuid,
        key: &str,
        contacts: HashMap<String, String>,
        timeout: f64,
        connect_timeout: f64,
    ) -> Result<Self, Failure> {
        if !credential(key)
            || !key.starts_with("ftk_")
            || key.len() <= 4
            || !valid_roster(&contacts)
        {
            return Err(Failure::unbuilt(
                "invalid Chert project credential or contact roster",
            ));
        }
        let mut headers = HeaderMap::new();
        headers.insert("x-chert-project-id", header(&project.to_string())?);
        Self::build(
            Line::Shared { id: line, contacts },
            "https://app.chert.dev/api/v1/shared-messages",
            headers,
            key,
            timeout,
            connect_timeout,
        )
    }

    fn build(
        line: Line,
        url: &str,
        mut headers: HeaderMap,
        key: &str,
        timeout: f64,
        connect: f64,
    ) -> Result<Self, Failure> {
        let mut bearer = header(&format!("Bearer {key}"))?;
        bearer.set_sensitive(true);
        headers.insert(AUTHORIZATION, bearer);
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let client = Client::new(Settings {
            timeouts: Timeouts::new(seconds(timeout)?, seconds(connect)?)?,
            max_retries: 0,
            retry: Rule {
                longest_asked: 0.0,
                past_it: Past::Final,
            },
            refused: |status, _| {
                Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
            },
            tried_again: tried_again!("roomkit::providers::imessage"),
        })?;
        let base = Url::parse(url).map_err(|_| Failure::unbuilt("invalid Chert endpoint"))?;
        Ok(Self {
            line,
            base,
            headers,
            client,
        })
    }

    /// Route a test provider to a loopback HTTP server and bypass proxies.
    #[cfg(any(feature = "replay", test))]
    #[doc(hidden)]
    pub fn point_at(&mut self, address: std::net::SocketAddr) -> bool {
        self.client.pointed_at([&mut self.base], address)
    }

    /// Check the timestamp and HMAC of the raw Dedicated webhook body.
    pub fn verify_signature(&self, payload: &[u8], signature: &str) -> bool {
        let Line::Dedicated {
            signing: Some(key), ..
        } = &self.line
        else {
            return false;
        };
        let Some((stamp, hex)) = signature
            .strip_prefix("t=")
            .and_then(|v| v.split_once(",v1="))
        else {
            return false;
        };
        let Ok(seconds) = stamp.parse::<u64>() else {
            return false;
        };
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        if stamp.len() > 12
            || !stamp.bytes().all(|b| b.is_ascii_digit())
            || hex.len() != 64
            || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return false;
        }
        let age = now.as_secs().abs_diff(seconds);
        if age > 300 || (age == 300 && seconds < now.as_secs() && now.subsec_nanos() > 0) {
            return false;
        }
        let mut tag = [0u8; 32];
        for (byte, pair) in tag.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
            let Some(value) = std::str::from_utf8(pair)
                .ok()
                .and_then(|v| u8::from_str_radix(v, 16).ok())
            else {
                return false;
            };
            *byte = value;
        }
        hmac::verify(key, &[stamp.as_bytes(), b".", payload].concat(), &tag).is_ok()
    }

    /// Send once. A successful receipt is acceptance, including a queued send (RFC §5.13).
    pub async fn send(&self, event: &RoomEvent, to: &str) -> ProviderResult {
        let mut url = self.base.clone();
        let mut headers = self.headers.clone();
        let body = match &self.line {
            Line::Dedicated { .. } => {
                let Some(text) = text(event) else {
                    return final_refusal("text_required");
                };
                let Some(path) = self.path("chats", to, Some("messages")) else {
                    return final_refusal("invalid_chat");
                };
                url = path;
                json!({"message":{"parts":[{"type":"text","value":text}],"idempotency_key":idempotency_key(event,to)}})
            }
            Line::Shared { id, contacts } => {
                let Some(phone) = contacts.get(to) else {
                    return final_refusal("unknown_contact");
                };
                let Some(text) = text(event) else {
                    return final_refusal("text_required");
                };
                if text.chars().count() > 4000 {
                    return final_refusal("text_too_long");
                }
                let key = idempotency_key(event, &format!("{id}/{to}"));
                let Ok(value) = header(&key) else {
                    return final_refusal("invalid_key");
                };
                headers.insert("idempotency-key", value);
                json!({"line_id":id.to_string(),"recipient":phone,"text":text})
            }
        };
        self.post(&url, &headers, &body).await
    }

    fn path(&self, collection: &str, id: &str, tail: Option<&str>) -> Option<Url> {
        if id.trim().is_empty()
            || matches!(id, "." | "..")
            || id.contains(['/', '\\'])
            || id.chars().any(char::is_control)
        {
            return None;
        }
        let mut url = self.base.clone();
        url.path_segments_mut()
            .ok()?
            .pop_if_empty()
            .extend([collection, id])
            .extend(tail);
        Some(url)
    }

    /// Start an authorized Dedicated conversation with a phone or Apple account.
    /// The returned chat ID is the address for subsequent replies.
    pub async fn send_to_handle(
        &self,
        event: &RoomEvent,
        handle: &str,
        phone_line_id: Option<&str>,
    ) -> ProviderResult {
        if !matches!(self.line, Line::Dedicated { .. }) {
            return final_refusal("dedicated_required");
        }
        let Some(text) = text(event) else {
            return final_refusal("text_required");
        };
        let email = handle.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.is_empty()
                && !domain.contains('@')
                && !handle.chars().any(char::is_whitespace)
        });
        if !email && !phone_number(handle) {
            return final_refusal("invalid_handle");
        }
        let mut body =
            json!({"phone":handle,"body":text,"idempotency_key":idempotency_key(event,handle)});
        if let Some(id) = phone_line_id.filter(|s| !s.is_empty())
            && let Some(data) = body.as_object_mut()
        {
            data.insert("phone_line_id".into(), id.into());
        }
        let Ok(url) = self.base.join("send") else {
            return final_refusal("invalid_endpoint");
        };
        self.post(&url, &self.headers, &body).await
    }

    async fn post(&self, url: &Url, headers: &HeaderMap, body: &Value) -> ProviderResult {
        let bytes = body.to_string();
        let call = Call {
            url,
            headers,
            body: Some(bytes.as_bytes()),
            token: None,
        };
        let Ok(answer) = self.client.answer(call).await else {
            return final_refusal("send_unconfirmed");
        };
        if !(200..300).contains(&answer.status) {
            return final_refusal(format!("http_{}", answer.status));
        }
        let Ok(value) = serde_json::from_slice::<Value>(&answer.body) else {
            return final_refusal("invalid_response");
        };
        receipt(&value)
    }
}

fn text(event: &RoomEvent) -> Option<&str> {
    let EventContent::Text(content) = &event.content else {
        return None;
    };
    (!content.body.trim().is_empty()).then_some(content.body.as_str())
}

fn idempotency_key(event: &RoomEvent, to: &str) -> String {
    let scope = json!([event.room_id.as_str(), event.id.as_str(), to]).to_string();
    let hash = digest::digest(&digest::SHA256, scope.as_bytes());
    let mut key = String::with_capacity(64);
    for byte in hash.as_ref() {
        use std::fmt::Write;
        let _ = write!(key, "{byte:02x}");
    }
    key
}

fn nonempty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.trim().is_empty())
}

fn receipt(value: &Value) -> ProviderResult {
    let data = value.get("data").filter(|v| v.is_object()).unwrap_or(value);
    let message = data
        .get("message")
        .filter(|v| v.is_object())
        .unwrap_or(data);
    let id = nonempty(message, "message_id").or_else(|| nonempty(message, "id"));
    let status = nonempty(message, "status").or_else(|| nonempty(message, "state"));
    let (Some(id), Some(status)) = (id, status) else {
        return final_refusal("invalid_response");
    };
    let mut result = if matches!(
        status,
        "queued" | "pending" | "dispatching" | "sent" | "delivered" | "read" | "duplicate"
    ) {
        ProviderResult::new(true)
    } else {
        final_refusal("send_unconfirmed")
    };
    result.provider_message_id = Some(id.to_owned());
    result.metadata.insert("status".into(), status.into());
    result.metadata.insert("retryable".into(), false.into());
    for key in ["chat_id", "service"] {
        if let Some(field) = nonempty(message, key) {
            result.metadata.insert(key.into(), field.into());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_keys_cannot_reach_the_dedicated_api() {
        assert!(!dedicated_secret("ftk_example"));
        assert!(!dedicated_secret("ftu_example"));
        assert!(!dedicated_secret("header\r\nvalue"));
        assert!(dedicated_secret("tenant-secret"));
    }

    #[test]
    fn masked_contacts_must_be_unique() {
        let mut roster = HashMap::from([("a".to_owned(), "+12025550100".to_owned())]);
        assert!(valid_roster(&roster));
        roster.insert("b".to_owned(), "+12125550100".to_owned());
        assert!(!valid_roster(&roster));
    }

    #[test]
    fn unknown_sends_keep_their_id_without_a_retry() {
        let result = receipt(&json!({"data":{"state":"unknown","id":"check-me"}}));
        assert!(!result.success);
        assert_eq!(result.provider_message_id.as_deref(), Some("check-me"));
        assert_eq!(result.metadata.get("retryable"), Some(&Value::Bool(false)));
    }

    #[test]
    fn queued_and_sent_keep_the_actual_service() {
        for status in ["queued", "sent"] {
            let result = receipt(&json!({"message":{"id":"out","service":"sms","status":status}}));
            assert!(result.success);
            assert_eq!(result.metadata.get("service"), Some(&json!("sms")));
            assert_eq!(result.metadata.get("status"), Some(&json!(status)));
        }
    }
}
