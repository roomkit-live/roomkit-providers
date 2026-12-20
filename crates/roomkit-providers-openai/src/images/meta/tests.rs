//! What the replay of Python's cases cannot show: a connection that cannot
//! be made, an answer of the size real images make, an empty key, and a
//! configuration Python's refuses.

use roomkit_ai::image::{GenerateOptions, ImageError, ImageProvider};
use roomkit_providers_client::harness::fake::{Fake, Reply};
use serde_json::json;

use super::{MetaImage, MetaImageConfig};

fn provider(base_url: String) -> MetaImage {
    let mut config = MetaImageConfig::new("placeholder-not-a-key");
    config.base_url = base_url;
    MetaImage::new(config).unwrap()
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
    let provider = provider(format!("http://{closed}/v1"));
    let failed = provider.generate("a fox", GenerateOptions::default()).await;
    let error = failure(failed.unwrap_err());
    assert!(error.retryable, "{error}");
    assert_eq!(error.status_code, None);
}

// Images are megabytes of base64: an answer past the shared client's few
// megabytes is read whole.
#[tokio::test]
async fn an_answer_of_megabytes_is_read_whole() {
    let payload = "A".repeat(5 << 20);
    let drawn = json!({ "data": [{ "b64_json": payload }] });
    let fake = Fake::serving(vec![Reply::json(200, drawn.to_string())]).await;
    let provider = provider(format!("http://{}/v1", fake.address));
    let images = provider.generate("a fox", GenerateOptions::default()).await;
    let [image] = images.unwrap().try_into().unwrap();
    let typed = "data:image/webp;base64,".len();
    assert_eq!(image.data.len(), typed + (5 << 20));
}

// A tool, a reasoning strength, a moderation or a format Python's
// configuration does not take is refused as it is read, as its `Literal`
// refuses it.
#[test]
fn a_configuration_of_values_meta_does_not_take_is_refused() {
    let refused = [
        ("tools", json!(["web_search", "code"])),
        ("reasoning_strength", json!("medium")),
        ("moderation", json!("strict")),
        ("output_format", json!("gif")),
    ];
    for (member, value) in refused {
        let mut written = json!({ "api_key": "placeholder-not-a-key" });
        written[member] = value;
        let read = serde_json::from_value::<MetaImageConfig>(written);
        assert!(read.is_err(), "{member}");
    }
    let taken = json!({
        "api_key": "placeholder-not-a-key",
        "tools": ["web_search", "image_search", "shell"],
        "reasoning_strength": "low",
        "moderation": "auto",
        "output_format": "jpeg",
    });
    serde_json::from_value::<MetaImageConfig>(taken).unwrap();
}

// An empty key sends no Authorization. Python's openai SDK builds no client
// without a key; the provider is built, as the chat providers are, for a
// gateway that authenticates otherwise.
#[tokio::test]
async fn an_empty_key_sends_no_bearer() {
    let drawn = json!({ "data": [{ "b64_json": "AAAA" }] });
    let fake = Fake::serving(vec![Reply::json(200, drawn.to_string())]).await;
    let mut config = MetaImageConfig::new("");
    config.base_url = format!("http://{}/v1", fake.address);
    let provider = MetaImage::new(config).unwrap();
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

#[test]
fn image_two_uses_exact_dimensions_and_file_references() {
    use roomkit_ai::{AiImagePart, image::ImageOptions};
    let mut config = MetaImageConfig::new("key");
    config.model = super::IMAGE_2.to_owned();
    config.safety_identifier = Some("opaque-identifier".into());
    let body = super::body_of(
        &config,
        "edit @Image1",
        Some("1281x721"),
        2,
        &ImageOptions::default(),
    )
    .unwrap();
    let edit = super::edited(
        body,
        &[
            AiImagePart::new("meta-file://file-abc123"),
            AiImagePart::new("https://example.org/b.png"),
        ],
    )
    .unwrap();
    assert_eq!(
        edit["images"],
        json!([{"file_id":"file-abc123"},{"image_url":"https://example.org/b.png"}])
    );
    assert_eq!(edit["size"], "1281x721");
    assert_eq!(edit["safety_identifier"], "opaque-identifier");
    assert!(!edit.contains_key("tool_enablement"));
    assert!(!format!("{config:?}").contains("opaque-identifier"));
    for size in [
        "auto",
        "512x512",
        "497x497",
        "2144x2144",
        "2880x1600",
        "1024x256",
    ] {
        assert!(super::size_of(size, true).is_ok(), "{size}");
    }
    for size in [
        "496x496",
        "2145x2145",
        "2881x1600",
        "1025x256",
        "256x1025",
        "4294967295x4294967295",
    ] {
        assert!(super::size_of(size, true).is_err(), "{size}");
    }
    assert!(super::size_of("16x9", false).is_ok());
    let provider = MetaImage::new(config.clone()).unwrap();
    assert!(provider.refuse(&ImageOptions::default(), 10, 10).is_ok());
    assert!(provider.refuse(&ImageOptions::default(), 10, 11).is_err());
    assert!(provider.refuse(&ImageOptions::default(), 11, 10).is_err());
    config.tools.push("shell".into());
    assert!(super::body_of(&config, "draw", None, 1, &ImageOptions::default()).is_err());
}
