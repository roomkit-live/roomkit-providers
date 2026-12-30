//! The Developer API's endpoint and paths (Python's `DEVELOPER_API_VERSION`,
//! as the google-genai SDK writes its URLs).

/// The Developer API, at its version.
pub(crate) const DEVELOPER_API: &str = "https://generativelanguage.googleapis.com/v1beta";

/// The header a request carries its key in.
pub(crate) const KEY_HEADER: &str = "x-goog-api-key";

/// What a short-lived token starts with, as Google's SDKs tell it from a key.
#[cfg(any(feature = "live", feature = "stt"))]
const TOKEN_PREFIX: &str = "auth_tokens/";

/// Open a `BidiGenerateContent` socket with an API key or a short-lived token.
///
/// Google reads a token on `BidiGenerateContentConstrained` only, and never
/// in the key's header.
#[cfg(any(feature = "live", feature = "stt"))]
pub(crate) async fn dial_bidi(
    url: &str,
    credential: &str,
    provider: &str,
) -> Result<roomkit_providers_client::realtime::Socket, roomkit::ChannelError> {
    use roomkit_providers_client::realtime::dial;

    if !credential.starts_with(TOKEN_PREFIX) {
        return dial(url, KEY_HEADER, credential, provider).await;
    }
    let mut url = reqwest::Url::parse(url)?;
    if url.path().ends_with(".BidiGenerateContent") {
        url.set_path(&format!("{}Constrained", url.path()));
    }
    let authorization = format!("Token {credential}");
    dial(url.as_str(), "authorization", &authorization, provider).await
}
