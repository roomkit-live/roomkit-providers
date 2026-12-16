//! Opt-in local webcam tool. The camera stays closed until a visual question.
#[cfg(feature = "local-video")]
mod local;
#[cfg(feature = "local-video")]
mod snapshot;

use roomkit::{ChannelError, video::VisionProvider};
use roomkit_ai::ToolEntry;
use std::sync::Arc;

pub(super) struct Webcam {
    tool: ToolEntry,
    vision: Arc<dyn VisionProvider>,
}

impl Webcam {
    pub(super) async fn open(enabled: bool) -> Result<Option<Self>, ChannelError> {
        if !enabled {
            return Ok(None);
        }
        #[cfg(feature = "local-video")]
        return local::connect().await.map(Some);
        #[cfg(not(feature = "local-video"))]
        Err("build voice_channel with --features local-video to use --webcam".into())
    }

    pub(super) fn tool(&self) -> ToolEntry {
        self.tool.clone()
    }

    pub(super) async fn close(self) -> Result<(), ChannelError> {
        self.vision.close().await
    }
}
