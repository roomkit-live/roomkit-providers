//! Local text recognition on selected video frames.
use crate::vision::{Backend, VisionVendor};
use roomkit_providers_apple_vision::AppleVisionOcr;
use std::sync::Arc;

pub(super) struct AppleVision;

impl VisionVendor for AppleVision {
    const NAME: &'static str = "apple";
    const LABEL: &'static str = "Apple Vision";

    fn create() -> Backend {
        Arc::new(AppleVisionOcr::new())
    }
}
