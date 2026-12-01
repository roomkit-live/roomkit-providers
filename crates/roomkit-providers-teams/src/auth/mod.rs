//! The check of the bearer token on a request the Bot Framework sends a
//! bot: Python's `roomkit.providers.teams._auth`.
//!
//! It accepts what botbuilder's `BotFrameworkAdapter` (4.17) accepts for a
//! bot on the public cloud with no skill: a token from the Bot Framework
//! channel or from the Emulator, signed with a key Microsoft publishes and
//! endorses for the activity's channel, within five minutes of its times.
//! A channel's token names the service URL its activity came from, and the
//! body must name the same: the provider sends its replies, and its own
//! token, to the service URL a conversation reference stores.

mod keys;
mod published;
mod token;

use serde_json::{Map, Value};

pub(crate) use self::keys::{Fetch, Keys};
pub(crate) use self::published::Published;
use self::token::Refused;
use crate::python::{equal, strip, truthy};

/// The Bot Framework channel's issuer, and the OpenID configuration naming
/// its keys.
pub(crate) const CHANNEL_ISSUER: &str = "https://api.botframework.com";
pub(crate) const CHANNEL_OPENID_CONFIGURATION: &str =
    "https://login.botframework.com/v1/.well-known/openidconfiguration";

/// The Emulator's issuers (the Azure AD tenants it gets tokens from), and
/// the OpenID configuration naming their keys: botbuilder's lists.
const EMULATOR_ISSUERS: [&str; 9] = [
    "https://sts.windows.net/d6d49420-f39b-4df7-a1dc-d59a935871db/",
    "https://login.microsoftonline.com/d6d49420-f39b-4df7-a1dc-d59a935871db/v2.0",
    "https://sts.windows.net/f8cdef31-a31e-4b4a-93e4-5f571e91255a/",
    "https://login.microsoftonline.com/f8cdef31-a31e-4b4a-93e4-5f571e91255a/v2.0",
    "https://sts.windows.net/72f988bf-86f1-41af-91ab-2d7cd011db47/",
    "https://sts.windows.net/cab8a31a-1906-4287-a0d8-4eef66b95f6e/",
    "https://login.microsoftonline.us/cab8a31a-1906-4287-a0d8-4eef66b95f6e/v2.0",
    "https://login.microsoftonline.us/f8cdef31-a31e-4b4a-93e4-5f571e91255a/",
    "https://login.microsoftonline.us/f8cdef31-a31e-4b4a-93e4-5f571e91255a/v2.0",
];
pub(crate) const EMULATOR_OPENID_CONFIGURATION: &str =
    "https://login.microsoftonline.com/common/v2.0/.well-known/openid-configuration";

/// The clock skew tolerated on a token's times, in seconds.
const CLOCK_TOLERANCE: f64 = 300.0;

/// The app id a skill names when it calls with no credentials.
const ANONYMOUS_SKILL: &str = "AnonymousSkill";

/// What a check reads its time and its keys from.
pub(crate) struct Instant<'a> {
    /// The instant the token's times are read against, in seconds since
    /// the epoch.
    pub now: f64,
    /// The instant of the clock the keys are kept by, in seconds.
    pub keys_now: f64,
    /// What fetches Microsoft's documents.
    pub fetch: &'a mut Fetch<'a>,
}

/// Whether `authorization`, a request's `Authorization` header
/// (`Bearer <token>`) or the bare token, authenticates `body` for the bot
/// `app_id`: Python's `verify_signature`, which strips the prefix and the
/// whitespace and refuses an empty token.
pub(crate) fn verify_authorization(
    authorization: &str,
    body: &[u8],
    app_id: &str,
    keys: &mut Keys,
    at: &mut Instant<'_>,
) -> bool {
    let token = strip(
        authorization
            .strip_prefix("Bearer ")
            .unwrap_or(authorization),
    );
    !token.is_empty() && verify_token(token, body, app_id, keys, at)
}

/// Whether `token` authenticates `body` as a request to the bot `app_id`:
/// Python's `verify_token`. Whatever fails (the network, a document, a
/// key, the token) refuses the request: a check that cannot finish never
/// accepts.
pub(crate) fn verify_token(
    token: &str,
    body: &[u8],
    app_id: &str,
    keys: &mut Keys,
    at: &mut Instant<'_>,
) -> bool {
    checked(token, body, app_id, keys, at).unwrap_or(false)
}

fn checked(
    text: &str,
    body: &[u8],
    app_id: &str,
    keys: &mut Keys,
    at: &mut Instant<'_>,
) -> Result<bool, Refused> {
    let activity = activity(body);
    let read = token::read(text)?;
    let Some(activity) = activity else {
        return Ok(false);
    };
    if is_skill(&read.claims) {
        return Ok(false);
    }
    let issuer = read.claims.get("iss").cloned().unwrap_or(Value::Null);
    let configuration = if issuer == CHANNEL_ISSUER {
        CHANNEL_OPENID_CONFIGURATION
    } else if EMULATOR_ISSUERS.iter().any(|named| issuer == *named) {
        EMULATOR_OPENID_CONFIGURATION
    } else {
        return Ok(false);
    };
    let key_id = read.header.get("kid").and_then(Value::as_str);
    let key = keys.signing_key(configuration, key_id, at.keys_now, &mut *at.fetch)?;
    endorsed(&key, &activity)?;
    token::signed_by(&read, &key)?;
    token::validate_claims(&read.claims, at.now, CLOCK_TOLERANCE)?;
    let claims = &read.claims;
    if configuration == CHANNEL_OPENID_CONFIGURATION {
        let service_url = activity.get("serviceUrl").unwrap_or(&Value::Null);
        let named = claims.get("serviceurl").unwrap_or(&Value::Null);
        return Ok(claims.get("aud").is_some_and(|aud| aud == app_id) && equal(named, service_url));
    }
    Ok(claims.contains_key("ver") && caller(claims).is_some_and(|caller| caller == app_id))
}

/// The activity the body holds, or none when it holds no JSON object.
fn activity(body: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice(body) {
        Ok(Value::Object(activity)) => Some(activity),
        _ => None,
    }
}

/// Python's `if endorsements and channel and channel not in endorsements:
/// raise`: a list holds the channel as an item, a text as a part (the
/// channel a text), an object as a key.
fn endorsed(key: &Map<String, Value>, activity: &Map<String, Value>) -> Result<(), Refused> {
    let endorsements = key.get("endorsements").unwrap_or(&Value::Null);
    let channel = activity.get("channelId").unwrap_or(&Value::Null);
    if !truthy(endorsements) || !truthy(channel) {
        return Ok(());
    }
    let holds = match (endorsements, channel) {
        (Value::Array(items), _) => items.iter().any(|item| equal(item, channel)),
        (Value::String(text), Value::String(channel)) => text.contains(channel.as_str()),
        (Value::Object(members), Value::String(channel)) => members.contains_key(channel),
        _ => false,
    };
    if holds {
        Ok(())
    } else {
        Err("the signing key is not endorsed for the activity's channel".to_owned())
    }
}

/// The app id that asked for the token: `appid` in a version 1.0 token
/// (or one with no version), `azp` in a 2.0 one, else none. Python's
/// `_caller`.
fn caller(claims: &Map<String, Value>) -> Option<&Value> {
    let version = claims.get("ver").unwrap_or(&Value::Null);
    if !truthy(version) || version == "1.0" {
        claims.get("appid")
    } else if version == "2.0" {
        claims.get("azp")
    } else {
        None
    }
}

/// Whether the token is a skill's (another bot calling this one), which
/// botbuilder refuses when no claims validator is configured. Python's
/// `_is_skill`, read on the claims before their signature is checked.
fn is_skill(claims: &Map<String, Value>) -> bool {
    if claims
        .get("appid")
        .is_some_and(|appid| appid == ANONYMOUS_SKILL)
    {
        return true;
    }
    let audience = claims.get("aud").unwrap_or(&Value::Null);
    if !claims.contains_key("ver") || !truthy(audience) || audience == CHANNEL_ISSUER {
        return false;
    }
    caller(claims).is_some_and(|caller| truthy(caller) && !equal(caller, audience))
}
