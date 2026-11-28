//! The Meta image provider held to the cases captured on RoomKit's Python
//! `MetaImageProvider` (`tests/fixtures/python_meta_image_cases.json`,
//! written by `scripts/generate_meta_image_cases.py` from
//! `scripts/meta_image_cases.py`): the same requests sent, the same images
//! or failure given.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::images::{
    IMAGE_GENERATE, IMAGE_WITH_OPTIONS, replayed_or_named,
};
use roomkit_providers_client::harness::named::{Named, fails};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::Value;

use super::{MetaImage, MetaImageConfig};

const FIXTURE: &str = include_str!("../../../tests/fixtures/python_meta_image_cases.json");

impl Replays for MetaImage {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: MetaImageConfig = serde_json::from_value(config.clone()).unwrap();
        Self::new(config)
    }

    fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    fn point_at(&mut self, fake: SocketAddr) {
        Self::point_at(self, fake);
    }
}

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[],
    only_python: &[
        (
            "never_connected",
            "Python's transport raises a connection error before any connection, which reads \
             as a request that never left: it may be tried again. The fake accepts every \
             connection, so the one it refuses is made then closed, which the client reads as \
             lost once sent: final. A connection that cannot be made may be tried again \
             (a_connection_never_made_may_be_tried_again).",
            &["the failure's retryable differs"],
            fails(None, false, "the connection to the provider failed"),
        ),
        (
            "an_answer_that_is_no_json",
            "Python's provider lets the JSON reader's own error out, a raw JSONDecodeError: \
             the provider's failure is a ProviderError, in the words of its JSON reader.",
            &["the failure's class differs", "the failure says"],
            fails(None, false, "expected ident at line 1 column 2"),
        ),
    ],
    by_its_own_rule: &[],
};

#[tokio::test]
async fn every_generation_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    let (as_python, named) = replayed_or_named::<MetaImage>(&fixture, &NAMED, IMAGE_GENERATE).await;
    assert_eq!((as_python, named), (51, 2));
}

#[tokio::test]
async fn every_generation_with_its_controls_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    let call = IMAGE_WITH_OPTIONS;
    let (as_python, named) = replayed_or_named::<MetaImage>(&fixture, &NAMED, call).await;
    assert_eq!((as_python, named), (15, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    use roomkit_providers_client::harness::images::{IMAGES, REFUSAL, refuses};
    use roomkit_providers_client::harness::self_test::REQUEST;
    let fixture = Fixture::read(FIXTURE);
    refuses::<MetaImage>(&fixture, "an_edit_of_one_reference", &REQUEST).await;
    refuses::<MetaImage>(&fixture, "three_images", &IMAGES).await;
    refuses::<MetaImage>(&fixture, "eleven_images", &REFUSAL).await;
}

// Python's catalogue of Meta's image models, read whole, each with its
// image capabilities.
#[test]
fn the_image_catalogue_reads_whole() {
    use roomkit_ai::image::ImageProvider;
    let written: Value =
        serde_json::from_str(include_str!("../../../catalog/meta_images.json")).unwrap();
    let models = MetaImage::available_models();
    assert_eq!(models.len(), written["models"].as_array().unwrap().len());
    let provider = MetaImage::new(MetaImageConfig::new("placeholder-not-a-key")).unwrap();
    let entry = provider.catalog_entry().unwrap();
    assert_eq!(entry.id(), "muse-image-1.0");
    assert!(entry.image().is_some());
}
