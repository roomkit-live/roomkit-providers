//! One optional webcam in the headset room. Joining keeps the device closed.
#[cfg(feature = "local-video")]
mod local;
#[cfg(feature = "local-video")]
mod snapshot;

use roomkit::{
    ChannelError, RoomKit,
    model::RoomId,
    video::{VideoSession, VisionProvider},
};
use roomkit_ai::ToolEntry;
use std::sync::Arc;

pub(super) struct Webcam {
    session: Arc<VideoSession>,
    tool: ToolEntry,
    vision: Arc<dyn VisionProvider>,
}

impl Webcam {
    pub(super) async fn attach(
        kit: &RoomKit,
        room: &RoomId,
        enabled: bool,
    ) -> Result<Option<Self>, ChannelError> {
        if !enabled {
            return Ok(None);
        }
        #[cfg(feature = "local-video")]
        return local::connect(kit, room).await.map(Some);
        #[cfg(not(feature = "local-video"))]
        {
            let _ = (kit, room);
            Err("build voice_channel with --features local-video to use --webcam".into())
        }
    }

    pub(super) fn tool(&self) -> ToolEntry {
        self.tool.clone()
    }

    pub(super) async fn close(self, kit: &RoomKit) -> Result<(), ChannelError> {
        let left = kit.leave(&self.session).await;
        left.and(self.vision.close().await)
    }
}
