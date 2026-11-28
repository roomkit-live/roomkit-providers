//! The xAI image provider held to the cases captured on RoomKit's Python
//! `XAIImageProvider` (`tests/fixtures/python_xai_image_cases.json`, written
//! by `scripts/generate_xai_image_cases.py` from
//! `scripts/xai_image_cases.py`): the same requests sent, the same images or
//! failure given.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::images::{
    IMAGE_GENERATE, IMAGE_WITH_OPTIONS, replayed_or_named,
};
use roomkit_providers_client::harness::named::{Does, Instead, Named, Says, fails};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::Value;

use super::{XaiImage, XaiImageConfig};

const FIXTURE: &str = include_str!("../../../tests/fixtures/python_xai_image_cases.json");

impl Replays for XaiImage {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: XaiImageConfig = serde_json::from_value(config.clone()).unwrap();
        Self::new(config)
    }

    fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    fn point_at(&mut self, fake: SocketAddr) {
        Self::point_at(self, fake);
    }
}

/// Why a generation that names a geometry sends its request, where
/// Python's sends none.
const UNSENT_GEOMETRY: &str = "Python passes aspect_ratio and resolution to the SDK's \
     images.generate, which takes neither: the generation fails before its request. xAI's REST \
     reference lists both in the body of /v1/images/generations, so the provider sends them \
     there (a_generation_sends_its_ratio_and_its_tier), as an edit does; the fake answers the \
     request Python never made with a 599 (HITL 4fbde7c8).";

/// How a generation that names a geometry differs from Python's, and what
/// it does instead: its one request, answered 599 by the fake.
const SENT_GEOMETRY: (&[&str], Instead) = (
    &[
        "1 requests sent, where Python sent 0",
        "the failure's status_code differs",
        "the failure says",
    ],
    Instead {
        requests: 1,
        does: Does::Fails(Some(599), false, None, Says::Exactly("Error code: 599")),
    },
);

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[
        ("a_size", UNSENT_GEOMETRY, SENT_GEOMETRY.0, SENT_GEOMETRY.1),
        (
            "a_configured_resolution",
            UNSENT_GEOMETRY,
            SENT_GEOMETRY.0,
            SENT_GEOMETRY.1,
        ),
    ],
    only_python: &[(
        "never_connected",
        "Python's transport raises a connection error before any connection, which reads as \
         a request that never left: it may be tried again. The fake accepts every connection, \
         so the one it refuses is made then closed, which the client reads as lost once sent: \
         final. A connection that cannot be made may be tried again \
         (a_connection_never_made_may_be_tried_again).",
        &["the failure's retryable differs"],
        fails(None, false, "the connection to the provider failed"),
    )],
    by_its_own_rule: &[
        (
            "a_refusal_of_a_long_body",
            "The shared client bounds every failure's text to 500 characters, the provider's \
             own words with what the server said: Python repeats the server's whole body.",
            &["the failure says"],
            Instead {
                requests: 1,
                does: Does::Fails(Some(400), false, None, Says::Holding("xxxxxxxxxx")),
            },
        ),
        (
            "an_answer_in_html",
            "Python's SDK hands on a page that is no JSON as text, which holds no image: Python \
             counts none. The provider reads every answer as JSON and says why this one is not.",
            &["the failure says"],
            fails(None, false, "expected value at line 1 column 1"),
        ),
    ],
};

#[tokio::test]
async fn every_generation_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    let (as_python, named) = replayed_or_named::<XaiImage>(&fixture, &NAMED, IMAGE_GENERATE).await;
    assert_eq!((as_python, named), (53, 5));
}

#[tokio::test]
async fn every_generation_with_its_controls_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    let call = IMAGE_WITH_OPTIONS;
    let (as_python, named) = replayed_or_named::<XaiImage>(&fixture, &NAMED, call).await;
    assert_eq!((as_python, named), (4, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    use roomkit_providers_client::harness::images::{IMAGES, REFUSAL, refuses};
    use roomkit_providers_client::harness::self_test::REQUEST;
    let fixture = Fixture::read(FIXTURE);
    refuses::<XaiImage>(&fixture, "an_edit_of_one_reference", &REQUEST).await;
    refuses::<XaiImage>(&fixture, "three_images", &IMAGES).await;
    refuses::<XaiImage>(&fixture, "a_ratio_xai_does_not_offer", &REFUSAL).await;
}

// Python's catalogue of xAI's image models, read whole, and which of them
// edit.
#[test]
fn the_image_catalogue_reads_whole() {
    use roomkit_ai::image::ImageProvider;
    let written: Value =
        serde_json::from_str(include_str!("../../../catalog/xai_images.json")).unwrap();
    let models = XaiImage::available_models();
    assert_eq!(models.len(), written["models"].as_array().unwrap().len());
    let provider = XaiImage::new(XaiImageConfig::new("placeholder-not-a-key")).unwrap();
    assert_eq!(
        provider.catalog_entry().unwrap().id(),
        "grok-imagine-image-2.0"
    );
    assert!(provider.supports_editing());
}
