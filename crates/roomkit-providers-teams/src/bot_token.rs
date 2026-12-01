//! The bot's token: roomkit-auth's Microsoft Entra identity of the bot a
//! configuration configures, as botbuilder asks MSAL for it, and its
//! failures in the words and the classes Python raises them in.

use roomkit_auth::{EntraApplication, EntraCertificate, EntraError, MicrosoftEntra};
use roomkit_providers_client::USER_AGENT;

use crate::TeamsConfig;
use crate::connector::CallFailed;

/// The scope of the bot's token.
const SCOPE: &str = "https://api.botframework.com/.default";

/// The tenant of a bot of every tenant: botbuilder's
/// `DEFAULT_CHANNEL_AUTH_TENANT`.
const BOTFRAMEWORK: &str = "botframework.com";

/// The identity of the bot `config` configures: its secret, else its
/// certificate; the tenant botbuilder asks of.
pub(crate) fn entra_of(config: &TeamsConfig) -> Result<MicrosoftEntra, EntraError> {
    let tenant = if config.tenant_id == "common" {
        BOTFRAMEWORK
    } else {
        &config.tenant_id
    };
    let application = EntraApplication {
        client_id: &config.app_id,
        tenant,
        scope: SCOPE,
    };
    if let Some(secret) = &config.app_password {
        return MicrosoftEntra::client_secret(application, secret, USER_AGENT);
    }
    let (Some(thumbprint), Some(private_key)) = (
        &config.certificate_thumbprint,
        &config.certificate_private_key,
    ) else {
        return Err(EntraError::Configuration);
    };
    let certificate = EntraCertificate {
        thumbprint,
        private_key,
        public_certificate: config.certificate_public.as_deref(),
    };
    MicrosoftEntra::certificate(application, certificate, USER_AGENT)
}

/// A failed token in Python's words: botbuilder's for a refusal, MSAL's
/// for an OpenID configuration that cannot be read; the port's own where
/// no answer came.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the error is non-exhaustive: one Python has no words for, now or added later, \
              says its own"
)]
pub(crate) fn token_failed(error: &EntraError, authority: &str) -> CallFailed {
    let class = match error {
        EntraError::Refused { .. } => "PermissionError",
        EntraError::NoAuthorityConfiguration => "ValueError",
        EntraError::MissingEndpoint(_) => "KeyError",
        EntraError::Status(_) => "MsalServiceError",
        _ => "ConnectionError",
    };
    CallFailed::of(class, token_words(error, authority))
}

/// The words of a failed token, as [`token_failed`] gives them.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the error is non-exhaustive: one Python has no words for, now or added later, \
              says its own"
)]
fn token_words(error: &EntraError, authority: &str) -> String {
    match error {
        EntraError::Refused { error, description } => format!(
            "Failed to get access token with error: {}, error_description: {}",
            error.as_deref().unwrap_or("Unknown error"),
            description
                .as_deref()
                .unwrap_or("Unknown error description")
        ),
        EntraError::NoAuthorityConfiguration => format!(
            "Unable to get authority configuration for {authority}. Authority would typically \
             be in a format of https://login.microsoftonline.com/your_tenant or \
             https://tenant_name.ciamlogin.com or \
             https://tenant_name.b2clogin.com/tenant.onmicrosoft.com/policy.  Also please \
             double check your tenant name or GUID is correct."
        ),
        EntraError::MissingEndpoint(named) => format!("'{named}'"),
        EntraError::Status(status) => format!("HTTP Error: {status}"),
        other => other.to_string(),
    }
}
