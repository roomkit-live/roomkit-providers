//! What the provider is configured with: Python's `TeamsConfig`, and the
//! JSON form a binding reads it from.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The tenant unless given: a multi-tenant bot's.
const COMMON: &str = "common";

/// The bot's app id and its credentials, a client secret or a certificate,
/// and the tenant its tokens are asked of: Python's `TeamsConfig`, built
/// with [`TeamsConfig::new`] and struct update. Exactly one mode of
/// authentication must be given ([`TeamsConfig::validate`]).
///
/// Its `Debug` never prints the secret or the private key, and its JSON
/// form masks them.
#[derive(Clone, PartialEq, Eq)]
pub struct TeamsConfig {
    /// The bot's app (client) id in Microsoft Entra.
    pub app_id: String,
    /// The client secret, for password authentication.
    pub app_password: Option<String>,
    /// The tenant the bot's tokens are asked of; `"common"` for a
    /// multi-tenant bot.
    pub tenant_id: String,
    /// The certificate's thumbprint (SHA-1, hexadecimal), for certificate
    /// authentication.
    pub certificate_thumbprint: Option<String>,
    /// The certificate's private key, PEM, for certificate authentication.
    pub certificate_private_key: Option<String>,
    /// The public certificate, PEM, sent in the assertion's `x5c` header so
    /// that Entra can check it by subject name and issuer; certificate
    /// authentication only.
    pub certificate_public: Option<String>,
}

impl TeamsConfig {
    /// The configuration of the bot whose app id is `app_id`, in the
    /// `"common"` tenant, with no credentials yet: give a password or a
    /// certificate.
    pub fn new(app_id: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into(),
            app_password: None,
            tenant_id: COMMON.to_owned(),
            certificate_thumbprint: None,
            certificate_private_key: None,
            certificate_public: None,
        }
    }

    /// Whether the bot authenticates with a certificate: Python's
    /// `uses_certificate_auth`.
    #[must_use]
    pub const fn uses_certificate_auth(&self) -> bool {
        self.certificate_thumbprint.is_some()
    }

    /// Python's validator: exactly one mode of authentication, a password
    /// or both halves of a certificate, and a public certificate only with
    /// a certificate.
    ///
    /// # Errors
    ///
    /// The first rule broken, in Python's words.
    pub fn validate(&self) -> Result<(), String> {
        let has_password = self.app_password.is_some();
        let has_thumbprint = self.certificate_thumbprint.is_some();
        let has_key = self.certificate_private_key.is_some();
        if has_password && (has_thumbprint || has_key) {
            return Err("Cannot specify both app_password and certificate fields. \
                 Use either password auth or certificate auth, not both."
                .to_owned());
        }
        if has_thumbprint != has_key {
            let missing = if has_thumbprint {
                "certificate_private_key"
            } else {
                "certificate_thumbprint"
            };
            return Err(format!(
                "Certificate auth requires both certificate_thumbprint \
                 and certificate_private_key (missing {missing})."
            ));
        }
        if !has_password && !has_thumbprint {
            return Err("Either app_password (for password auth) or \
                 certificate_thumbprint + certificate_private_key \
                 (for certificate auth) must be provided."
                .to_owned());
        }
        if self.certificate_public.is_some() && !has_thumbprint {
            return Err("certificate_public is only valid with certificate auth.".to_owned());
        }
        Ok(())
    }
}

impl fmt::Debug for TeamsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hidden = |secret: &Option<String>| secret.as_ref().map(|_| "hidden");
        f.debug_struct("TeamsConfig")
            .field("app_id", &self.app_id)
            .field("app_password", &hidden(&self.app_password))
            .field("tenant_id", &self.tenant_id)
            .field("certificate_thumbprint", &self.certificate_thumbprint)
            .field(
                "certificate_private_key",
                &hidden(&self.certificate_private_key),
            )
            .field("certificate_public", &self.certificate_public)
            .finish()
    }
}

/// The configuration as it is read: Python's members, its default tenant,
/// its validator. A member Python does not have is ignored, as Python
/// ignores it.
#[derive(Deserialize)]
#[serde(expecting = "a Teams configuration, as a JSON object")]
struct Form {
    app_id: String,
    #[serde(default)]
    app_password: Option<String>,
    #[serde(default = "common")]
    tenant_id: String,
    #[serde(default)]
    certificate_thumbprint: Option<String>,
    #[serde(default)]
    certificate_private_key: Option<String>,
    #[serde(default)]
    certificate_public: Option<String>,
}

fn common() -> String {
    COMMON.to_owned()
}

impl<'de> Deserialize<'de> for TeamsConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        let config = Self {
            app_id: form.app_id,
            app_password: form.app_password,
            tenant_id: form.tenant_id,
            certificate_thumbprint: form.certificate_thumbprint,
            certificate_private_key: form.certificate_private_key,
            certificate_public: form.certificate_public,
        };
        config.validate().map_err(D::Error::custom)?;
        Ok(config)
    }
}

/// How a secret is written in a configuration's JSON form: pydantic's
/// `SecretStr` in `model_dump(mode="json")`, an empty one as it is.
fn masked(secret: Option<&String>) -> Option<&'static str> {
    secret.map(|secret| if secret.is_empty() { "" } else { "**********" })
}

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the secret and the private key masked.
#[derive(Serialize)]
struct Written<'a> {
    app_id: &'a str,
    app_password: Option<&'a str>,
    tenant_id: &'a str,
    certificate_thumbprint: Option<&'a str>,
    certificate_private_key: Option<&'a str>,
    certificate_public: Option<&'a str>,
}

impl Serialize for TeamsConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            app_id: &self.app_id,
            app_password: masked(self.app_password.as_ref()),
            tenant_id: &self.tenant_id,
            certificate_thumbprint: self.certificate_thumbprint.as_deref(),
            certificate_private_key: masked(self.certificate_private_key.as_ref()),
            certificate_public: self.certificate_public.as_deref(),
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_a_secret() {
        let config = TeamsConfig {
            app_password: Some("placeholder-not-a-secret".to_owned()),
            ..TeamsConfig::new("app-1")
        };
        let shown = format!("{config:?}");
        assert!(
            !shown.contains("not-a-secret") && shown.contains("hidden"),
            "{shown}"
        );
    }
}
