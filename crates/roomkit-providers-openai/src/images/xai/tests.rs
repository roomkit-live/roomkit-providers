//! What the replay of Python's cases cannot show: a connection that cannot
//! be made, the geometry of a generation, which Python never sends, an
//! answer of the size real images make, and the words of a refusal, which
//! the replay does not compare.

use roomkit_ai::image::{GenerateOptions, ImageError, ImageProvider};
use roomkit_providers_client::harness::fake::{Fake, Reply};
use serde_json::{Value, json};

use super::{XaiImage, XaiImageConfig};

/// A one-pixel PNG, as base64.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn provider(base_url: String, resolution: Option<&str>) -> XaiImage {
    let mut config = XaiImageConfig::new("placeholder-not-a-key");
    config.base_url = base_url;
    config.resolution = resolution.map(str::to_owned);
    XaiImage::new(config).unwrap()
}

fn failure(failed: ImageError) -> roomkit_ai::ProviderError {
    match failed {
        ImageError::Provider(error) => error,
        ImageError::Value(refused) => panic!("refused before any request: {refused}"),
    }
}

// A connection that cannot be made: the request never left, so the vendor
// ran nothing and it may be tried again, as Python's `never_sent` reads it.
#[tokio::test]
async fn a_connection_never_made_may_be_tried_again() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = listener.local_addr().unwrap();
    drop(listener);
    let provider = provider(format!("http://{closed}/v1"), None);
    let failed = provider.generate("a fox", GenerateOptions::default()).await;
    let error = failure(failed.unwrap_err());
    assert!(error.retryable, "{error}");
    assert_eq!(error.status_code, None);
}

// A generation names its geometry as xAI's REST reference takes it, in the
// body of /v1/images/generations: a size as a ratio and a tier, which win
// over the configured tier, else the configured tier alone. Python's
// provider hands both to the SDK's images.generate, which takes neither,
// and sends no request (questioned: a_size, a_configured_resolution).
#[tokio::test]
async fn a_generation_sends_its_ratio_and_its_tier() {
    let asked = [
        (Some("1024x768"), None, json!("4:3"), json!("1k")),
        (Some("600x1300"), Some("1k"), json!("9:19.5"), json!("2k")),
        (None, Some("2k"), Value::Null, json!("2k")),
    ];
    for (size, configured, aspect_ratio, resolution) in asked {
        let drawn = json!({ "data": [{ "b64_json": PNG, "mime_type": "image/png" }] });
        let fake = Fake::serving(vec![Reply::json(200, drawn.to_string())]).await;
        let provider = provider(format!("http://{}/v1", fake.address), configured);
        let options = GenerateOptions {
            size: size.map(str::to_owned),
            ..GenerateOptions::default()
        };
        let images = provider.generate("a fox", options).await.unwrap();
        assert_eq!(images.len(), 1);
        let [seen] = fake.seen().try_into().unwrap();
        assert_eq!(seen.target, "/v1/images/generations");
        let body: Value = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!(body["aspect_ratio"], aspect_ratio, "{size:?}");
        assert_eq!(body["resolution"], resolution, "{size:?}");
    }
}

// Images of the largest tier are megabytes of base64: an answer past the
// shared client's few megabytes is read whole.
#[tokio::test]
async fn an_answer_of_megabytes_is_read_whole() {
    let payload = "A".repeat(5 << 20);
    let drawn = json!({ "data": [{ "b64_json": payload, "mime_type": "image/jpeg" }] });
    let fake = Fake::serving(vec![Reply::json(200, drawn.to_string())]).await;
    let provider = provider(format!("http://{}/v1", fake.address), None);
    let images = provider.generate("a fox", GenerateOptions::default()).await;
    let [image] = images.unwrap().try_into().unwrap();
    assert_eq!(
        image.data.len(),
        "data:image/jpeg;base64,".len() + (5 << 20)
    );
}

// A refusal whose body is JSON says the status, then the body, as Python's
// SDK worded it through 3.0.0 (`status_error_text`); a body that is no
// JSON is said alone.
#[tokio::test]
async fn a_refusal_says_its_status_then_its_body() {
    let refused = json!({ "error": "the prompt was refused" }).to_string();
    let replies = vec![
        Reply::json(400, refused.clone()),
        Reply::json(502, "Bad gateway"),
    ];
    let fake = Fake::serving(replies).await;
    let provider = provider(format!("http://{}/v1", fake.address), None);
    let said = [
        format!("Error code: 400 - {refused}"),
        "Bad gateway".to_owned(),
    ];
    for said in said {
        let failed = provider.generate("a fox", GenerateOptions::default()).await;
        let error = failure(failed.unwrap_err());
        assert_eq!(error.message, said);
    }
}

// An empty key sends no Authorization. Python's openai SDK builds no client
// without a key; the provider is built, as the chat providers are, for a
// gateway that authenticates otherwise.
#[tokio::test]
async fn an_empty_key_sends_no_bearer() {
    let drawn = json!({ "data": [{ "b64_json": PNG }] });
    let fake = Fake::serving(vec![Reply::json(200, drawn.to_string())]).await;
    let mut config = XaiImageConfig::new("");
    config.base_url = format!("http://{}/v1", fake.address);
    let provider = XaiImage::new(config).unwrap();
    provider
        .generate("a fox", GenerateOptions::default())
        .await
        .unwrap();
    let [seen] = fake.seen().try_into().unwrap();
    assert!(
        !seen.headers.contains_key("authorization"),
        "{:?}",
        seen.headers
    );
}
