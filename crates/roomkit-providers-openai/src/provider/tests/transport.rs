//! An application can refuse, inspect or carry every HTTP attempt.
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use roomkit_ai::AiProvider;
use roomkit_providers_http::{ValidatePublicUrlOptions, validate_public_url};
use serde_json::json;

use super::{Fake, Reply, behind, chunk, drained, ending, events, hello, saying};
use crate::{HttpTransport, HttpTransportError, HttpTransportFuture, OpenAi, OpenAiConfig};

/// The original URL is checked before redirecting accepted requests to a local
/// fixture. No DNS query or external connection is made in this test.
struct CheckedFake {
    endpoint: SocketAddr,
    attempts: Mutex<Vec<String>>,
}

impl CheckedFake {
    fn new(fake: &Fake) -> Arc<Self> {
        Arc::new(Self {
            endpoint: fake.address,
            attempts: Mutex::default(),
        })
    }
}

impl HttpTransport for CheckedFake {
    fn send(
        &self,
        client: reqwest::Client,
        mut request: reqwest::Request,
    ) -> HttpTransportFuture<'_> {
        Box::pin(async move {
            self.attempts
                .lock()
                .unwrap()
                .push(request.url().path().to_owned());
            let options = ValidatePublicUrlOptions {
                resolve_dns: false,
                ..Default::default()
            };
            validate_public_url(request.url().as_str(), &options)
                .map_err(|_| HttpTransportError::Refused)?;
            // Only the fixture is ever dialled. A real policy must constrain
            // DNS at connection time as well as checking literal addresses.
            let mut destination =
                reqwest::Url::parse(&format!("http://{}/", self.endpoint)).unwrap();
            destination.set_path(request.url().path());
            *request.url_mut() = destination;
            client
                .execute(request)
                .await
                .map_err(HttpTransportError::Network)
        })
    }
}

#[tokio::test]
async fn refusal_never_retries_or_falls_back_to_the_default_client() {
    let fake = Fake::serving(vec![saying("unexpected")]).await;
    let transport = CheckedFake::new(&fake);
    let config = OpenAiConfig {
        max_retries: 2,
        ..behind(&format!("http://{}/v1", fake.address))
    };
    let provider = OpenAi::with_transport(config, Arc::<CheckedFake>::clone(&transport)).unwrap();
    let refusal = provider.generate(&hello()).await.unwrap_err();
    assert!(refusal.to_string().contains("HTTP transport refused"));
    assert_eq!(transport.attempts.lock().unwrap().len(), 1);
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn retries_streams_and_listings_all_use_the_transport() {
    let mut chunks = vec![chunk(&json!({"content":"Yes."}))];
    chunks.extend(ending("stop", 12, 3));
    let fake = Fake::serving(vec![
        Reply::json(503, "{}"),
        saying("Yes."),
        events(&chunks),
        Reply::json(200, r#"{"data":[]}"#),
    ])
    .await;
    let transport = CheckedFake::new(&fake);
    let config = OpenAiConfig {
        max_retries: 1,
        ..behind("https://model.example/v1")
    };
    let provider = OpenAi::with_transport(config, Arc::<CheckedFake>::clone(&transport)).unwrap();
    assert_eq!(provider.generate(&hello()).await.unwrap().content, "Yes.");
    let (_, failure) = drained(provider.generate_structured_stream(&hello())).await;
    assert!(failure.is_none(), "{failure:?}");
    provider.list_models().await.unwrap();
    assert_eq!(
        *transport.attempts.lock().unwrap(),
        [
            "/v1/chat/completions",
            "/v1/chat/completions",
            "/v1/chat/completions",
            "/v1/models"
        ]
    );
    assert_eq!(fake.seen().len(), 4);
}

#[tokio::test]
async fn a_redirect_does_not_escape_the_transport() {
    let other = Fake::serving(vec![saying("unexpected")]).await;
    let mut reply = Reply::json(307, "{}");
    let Reply::Answer { headers, .. } = &mut reply else {
        unreachable!()
    };
    headers.push(("location".to_owned(), format!("http://{}/", other.address)));
    let fake = Fake::serving(vec![reply]).await;
    let transport = CheckedFake::new(&fake);
    let provider = OpenAi::with_transport(behind("https://model.example/v1"), transport).unwrap();
    provider.generate(&hello()).await.unwrap_err();
    assert_eq!(fake.seen().len(), 1);
    assert!(other.seen().is_empty());
}

#[tokio::test]
async fn dropping_a_custom_stream_closes_the_connection() {
    use roomkit_ai::StreamEvent;
    use roomkit_providers_client::items::next;

    use crate::replay::fake::Ending;
    use crate::tests::support::stream_reply;

    let event = format!("data: {}\n\n", chunk(&json!({"content": "Hello"})));
    let fake = Fake::serving(vec![stream_reply(vec![event.into_bytes()], Ending::Silent)]).await;
    let provider =
        OpenAi::with_transport(behind("https://model.example/v1"), CheckedFake::new(&fake))
            .unwrap();
    let request = hello();
    let mut stream = provider.generate_structured_stream(&request);
    let first = next(&mut stream).await;
    assert!(matches!(first, Some(Ok(StreamEvent::TextDelta(delta))) if delta.text == "Hello"));
    drop(stream);
    tokio::time::timeout(std::time::Duration::from_secs(10), fake.closed())
        .await
        .expect("the custom connection stayed open after cancellation");
}

/// A transport of the application's whose timeout ran out, by its attempts.
struct TimingOut {
    unsent: bool,
    attempts: Mutex<u32>,
}

impl HttpTransport for TimingOut {
    fn send(&self, _: reqwest::Client, _: reqwest::Request) -> HttpTransportFuture<'_> {
        *self.attempts.lock().unwrap() += 1;
        let unsent = self.unsent;
        Box::pin(async move { Err(HttpTransportError::TimedOut { unsent }) })
    }
}

#[tokio::test]
async fn a_timeout_of_the_transport_fails_as_the_client_s_own() {
    for unsent in [false, true] {
        let transport = Arc::new(TimingOut {
            unsent,
            attempts: Mutex::default(),
        });
        let config = OpenAiConfig {
            max_retries: 0,
            ..behind("https://model.example/v1")
        };
        let asked = Arc::<TimingOut>::clone(&transport);
        let provider = OpenAi::with_transport(config, asked).unwrap();
        let failure = provider.generate(&hello()).await.unwrap_err();
        assert_eq!(failure.message, "Request timed out.");
        assert!(failure.retryable && !failure.before_request);
        assert_eq!(*transport.attempts.lock().unwrap(), 1);
    }
}
