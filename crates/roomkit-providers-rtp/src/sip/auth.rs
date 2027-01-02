//! Digest credentials for INVITE and REGISTER. SIP header construction and
//! canonicalization are shared with the transport-independent signaling library.
use super::{SipVoiceBackendOptions, signaling::token};
use aiosipua::{
    auth::{Algorithm, Digest},
    call::IncomingCall,
    headers::Auth,
    wire::{Message, StartLine},
};
use roomkit::ChannelError;
use sha2::{Digest as _, Sha256};
use std::{collections::HashMap, fmt, net::SocketAddr, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::time::Instant;

/// Lookup for inbound SIP users. Returning None falls back to the static user table.
pub type AuthResolver = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// One SIP account used to answer a challenge from the configured peer.
#[derive(Clone)]
pub struct SipDigestAuth {
    username: String,
    password: String,
}
impl fmt::Debug for SipDigestAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SipDigestAuth").finish_non_exhaustive()
    }
}

fn param<'a>(header: &'a Auth, name: &str) -> Option<&'a str> {
    header
        .params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, v)| v.as_str())
}

pub(super) fn valid_field(value: &str) -> bool {
    !value.is_empty() && !value.contains(['"', '\\']) && !value.chars().any(char::is_control)
}

// A live dialog keeps its INVITE for retransmissions and transaction matching.
pub(super) fn strip_credentials(message: &mut Message) {
    message.headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("authorization")
            && !name.eq_ignore_ascii_case("proxy-authorization")
    });
}

fn parse(value: &str) -> Option<Auth> {
    let mut auth = Auth::parse(value);
    if !auth.scheme.eq_ignore_ascii_case("Digest") {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    for (k, v) in &mut auth.params {
        k.make_ascii_lowercase();
        if !seen.insert(k.as_str()) || v.contains(['"', '\\']) || v.chars().any(char::is_control) {
            return None;
        }
    }
    Some(auth)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn credentials(
    user: &str,
    password: &str,
    method: &str,
    uri: &str,
    challenge: &Auth,
) -> Result<Auth, ChannelError> {
    if !valid_field(user) || user.contains(':') || !valid_field(uri) {
        return Err("invalid SIP Digest username or URI".into());
    }
    let digest = Digest {
        username: user,
        password,
        method,
        uri,
        nonce_count: 1,
    };
    digest
        .credentials::<ChannelError>(
            challenge,
            |algo, input| {
                Ok(match algo {
                    Algorithm::Md5 => hex(&md5::Md5::digest(input)),
                    Algorithm::Sha256 => hex(&Sha256::digest(input)),
                })
            },
            || Ok(token()),
        )?
        .ok_or_else(|| "unsupported SIP Digest challenge".into())
}

impl SipDigestAuth {
    /// Supply the account for a single outbound call or registration.
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
        }
    }

    pub(super) fn authorize(
        &self,
        request: &mut Message,
        reply: &Message,
    ) -> Result<(), ChannelError> {
        let (challenge, header) = match reply.start {
            StartLine::Response { status: 401, .. } => ("www-authenticate", "Authorization"),
            StartLine::Response { status: 407, .. } => {
                ("proxy-authenticate", "Proxy-Authorization")
            }
            StartLine::Request { .. } | StartLine::Response { .. } => {
                return Err("expected a SIP authentication challenge".into());
            }
        };
        let StartLine::Request { method, uri, .. } = &request.start else {
            return Err("missing SIP request".into());
        };
        let auth = reply
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(challenge))
            .filter_map(|(_, v)| parse(v))
            .filter(|h| param(h, "realm").is_some() && param(h, "nonce").is_some_and(valid_field))
            .max_by_key(|h| {
                param(h, "algorithm").is_some_and(|a| a.eq_ignore_ascii_case("SHA-256"))
            })
            .ok_or("missing SIP Digest challenge")?;
        let value = credentials(&self.username, &self.password, method, uri, &auth)?.format(true);
        request.set(header, &value);
        Ok(())
    }
}

struct Issued {
    expires: Instant,
    peer: SocketAddr,
    call_id: String,
    uri: String,
}

pub(super) enum Decision {
    Reply(Message),
    Allow,
    Resolve(roomkit::voice::VoiceFuture<'static, bool>),
}

#[derive(Default)]
pub(super) struct Challenges(HashMap<String, Issued>);

impl Challenges {
    pub(super) fn expire(&mut self, now: Instant) {
        self.0.retain(|_, v| v.expires > now);
    }

    fn issue(
        &mut self,
        call: &mut IncomingCall,
        peer: SocketAddr,
        uri: String,
        realm: &str,
    ) -> Result<Message, ChannelError> {
        let now = Instant::now();
        if self.0.len() >= 1024 {
            self.expire(now);
            if self.0.len() >= 1024 {
                return Ok(call.reject(503, "Service Unavailable")?);
            }
        }
        let nonce = token();
        self.0.insert(
            nonce.clone(),
            Issued {
                expires: now + Duration::from_secs(30),
                peer,
                call_id: call.dialog.call_id.clone(),
                uri,
            },
        );
        let mut reply = call.reject(401, "Unauthorized")?;
        reply.set(
            "WWW-Authenticate",
            &format!("Digest realm=\"{realm}\", nonce=\"{nonce}\", algorithm=MD5"),
        );
        Ok(reply)
    }

    pub(super) fn check(
        &mut self,
        options: &SipVoiceBackendOptions,
        resolver: Option<super::AsyncAuthResolver>,
        peer: SocketAddr,
        call: &mut IncomingCall,
    ) -> Result<Decision, ChannelError> {
        if options.auth_users.is_empty() && resolver.is_none() {
            return Ok(Decision::Allow);
        }
        let StartLine::Request { uri, .. } = &call.invite.start else {
            return Err("missing SIP request".into());
        };
        let realm = &options.auth_realm;
        let Some(auth) = call.invite.first("authorization").and_then(parse) else {
            return self
                .issue(call, peer, uri.clone(), realm)
                .map(Decision::Reply);
        };
        let nonce = param(&auth, "nonce").unwrap_or_default();
        if !self.0.get(nonce).is_some_and(|entry| {
            entry.peer == peer
                && entry.expires > Instant::now()
                && entry.call_id == call.dialog.call_id
                && entry.uri == *uri
        }) {
            return self
                .issue(call, peer, uri.clone(), realm)
                .map(Decision::Reply);
        }
        self.0.remove(nonce);
        let Some(user) = param(&auth, "username") else {
            return Ok(Decision::Reply(call.reject(403, "Forbidden")?));
        };
        let fallback = options.auth_users.get(user).cloned();
        if let Some(lookup) = resolver {
            let (user, uri, realm) = (user.to_owned(), uri.clone(), realm.clone());
            return Ok(Decision::Resolve(Box::pin(async move {
                let password = lookup(user).await?.or(fallback);
                Ok(verify(&realm, &auth, &uri, password.as_deref()))
            })));
        }
        if verify(realm, &auth, uri, fallback.as_deref()) {
            return Ok(Decision::Allow);
        }
        Ok(Decision::Reply(call.reject(403, "Forbidden")?))
    }
}

fn verify(realm: &str, auth: &Auth, uri: &str, password: Option<&str>) -> bool {
    let (Some(user), Some(nonce), Some(password)) =
        (param(auth, "username"), param(auth, "nonce"), password)
    else {
        return false;
    };
    let Some(response) = param(auth, "response") else {
        return false;
    };
    if param(auth, "realm") != Some(realm)
        || param(auth, "uri") != Some(uri)
        || param(auth, "qop").is_some()
        || !param(auth, "algorithm")
            .unwrap_or("MD5")
            .eq_ignore_ascii_case("MD5")
    {
        return false;
    }
    let challenge = Auth {
        scheme: "Digest".into(),
        params: vec![
            ("realm".into(), realm.to_owned()),
            ("nonce".into(), nonce.into()),
        ],
    };
    let Ok(expected) = credentials(user, password, "INVITE", uri, &challenge) else {
        return false;
    };
    param(&expected, "response")
        .is_some_and(|value| bool::from(value.as_bytes().ct_eq(response.as_bytes())))
}
