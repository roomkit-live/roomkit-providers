//! The keys the Bot Framework signs its tokens with, kept as botbuilder
//! keeps them: the JWKS an OpenID configuration names, fetched again past
//! a day, or for a key id it lacks, at most once an hour.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::token::Refused;
use crate::python::equal;

/// How long fetched keys are kept, in seconds: botbuilder's.
pub(crate) const KEYS_LIFETIME: f64 = 24.0 * 3600.0;
/// How soon a key id the kept keys lack may fetch them again, in seconds.
pub(crate) const UNKNOWN_KEY_RETRY: f64 = 3600.0;

/// What fetches the JSON document at an URL: an OpenID configuration or a
/// JWKS.
pub(crate) type Fetch<'a> = dyn FnMut(&str) -> Result<Value, Refused> + Send + 'a;

/// The keys each OpenID configuration named, with when they were fetched,
/// in seconds of the clock they are kept by.
#[derive(Clone, Debug, Default)]
pub(crate) struct Keys {
    published: HashMap<String, (f64, Value)>,
}

impl Keys {
    /// The key whose `kid` is `key_id`, published under `configuration`,
    /// at the instant `now` of the keys' clock: from the keys fetched
    /// within a day; a key id they lack fetches them again, at most once an
    /// hour. Python's `_signing_key`.
    pub(crate) fn signing_key(
        &mut self,
        configuration: &str,
        key_id: Option<&str>,
        now: f64,
        fetch: &mut Fetch<'_>,
    ) -> Result<Map<String, Value>, Refused> {
        let (mut fetched_at, mut keys) = self
            .published
            .get(configuration)
            .cloned()
            .unwrap_or((f64::NEG_INFINITY, Value::Array(Vec::new())));
        if now - fetched_at > KEYS_LIFETIME {
            (fetched_at, keys) = self.fetch_keys(configuration, now, fetch)?;
        }
        let mut key = find(&keys, key_id)?;
        if key.is_none() && now - fetched_at > UNKNOWN_KEY_RETRY {
            (_, keys) = self.fetch_keys(configuration, now, fetch)?;
            key = find(&keys, key_id)?;
        }
        key.ok_or_else(|| format!("no published key has the id {key_id:?}"))
    }

    /// Keeps the keys `other` fetched later than these: what a check that
    /// worked on a copy brings back, a check alongside it having fetched
    /// keys too.
    pub(crate) fn merge(&mut self, other: Self) {
        for (configuration, fetched) in other.published {
            let newer = self
                .published
                .get(&configuration)
                .is_none_or(|kept| kept.0 < fetched.0);
            if newer {
                self.published.insert(configuration, fetched);
            }
        }
    }

    /// The keys in the JWKS `configuration` names, kept with `now`.
    fn fetch_keys(
        &mut self,
        configuration: &str,
        now: f64,
        fetch: &mut Fetch<'_>,
    ) -> Result<(f64, Value), Refused> {
        let named = fetch(configuration)?;
        let jwks_uri = named
            .get("jwks_uri")
            .and_then(Value::as_str)
            .ok_or("the configuration names no jwks_uri")?
            .to_owned();
        let keys = fetch(&jwks_uri)?
            .get("keys")
            .cloned()
            .ok_or("the JWKS holds no keys")?;
        self.published
            .insert(configuration.to_owned(), (now, keys.clone()));
        Ok((now, keys))
    }
}

/// The first of `keys` whose `kid` is `key_id`; a token naming none has
/// none. Python's `_find`, which calls `.get` on each key it tries: a key
/// that is no object before the one found fails.
fn find(keys: &Value, key_id: Option<&str>) -> Result<Option<Map<String, Value>>, Refused> {
    let Some(key_id) = key_id else {
        return Ok(None);
    };
    let Value::Array(keys) = keys else {
        return Err("the JWKS's keys are no list".to_owned());
    };
    for key in keys {
        let Value::Object(key) = key else {
            return Err("a JWKS key is no object".to_owned());
        };
        if key
            .get("kid")
            .is_some_and(|kid| equal(kid, &Value::from(key_id)))
        {
            return Ok(Some(key.clone()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const CONFIGURATION: &str = "https://login.example/openid";
    const KEYS_URL: &str = "https://login.example/keys";

    /// A fetch of the two documents, counting the JWKS's fetches.
    fn served(fetches: &mut usize) -> impl FnMut(&str) -> Result<Value, Refused> + Send + '_ {
        move |url| {
            if url == KEYS_URL {
                *fetches += 1;
                Ok(json!({"keys": [{"kid": "k1", "kty": "RSA"}]}))
            } else {
                Ok(json!({"jwks_uri": KEYS_URL}))
            }
        }
    }

    #[test]
    fn the_keys_are_fetched_once_a_day() {
        let (mut keys, mut fetches) = (Keys::default(), 0);
        let mut fetch = served(&mut fetches);
        for now in [1000.0, 1001.0, 1000.0 + KEYS_LIFETIME] {
            keys.signing_key(CONFIGURATION, Some("k1"), now, &mut fetch)
                .unwrap();
        }
        keys.signing_key(
            CONFIGURATION,
            Some("k1"),
            1001.0 + KEYS_LIFETIME,
            &mut fetch,
        )
        .unwrap();
        drop(fetch);
        assert_eq!(fetches, 2);
    }

    #[test]
    fn a_key_id_the_keys_lack_fetches_them_again_at_most_once_an_hour() {
        let (mut keys, mut fetches) = (Keys::default(), 0);
        let mut fetch = served(&mut fetches);
        keys.signing_key(CONFIGURATION, Some("k1"), 1000.0, &mut fetch)
            .unwrap();
        assert!(
            keys.signing_key(
                CONFIGURATION,
                Some("k9"),
                1000.0 + UNKNOWN_KEY_RETRY,
                &mut fetch
            )
            .is_err()
        );
        assert!(
            keys.signing_key(
                CONFIGURATION,
                Some("k9"),
                1001.0 + UNKNOWN_KEY_RETRY,
                &mut fetch
            )
            .is_err()
        );
        drop(fetch);
        assert_eq!(fetches, 2);
    }

    #[test]
    fn a_failed_fetch_keeps_nothing() {
        let mut keys = Keys::default();
        let mut failing = |_: &str| Err("unreachable".to_owned());
        assert!(
            keys.signing_key(CONFIGURATION, Some("k1"), 1000.0, &mut failing)
                .is_err()
        );
        let mut fetches = 0;
        let mut fetch = served(&mut fetches);
        keys.signing_key(CONFIGURATION, Some("k1"), 1001.0, &mut fetch)
            .unwrap();
        drop(fetch);
        assert_eq!(fetches, 1);
    }
}
