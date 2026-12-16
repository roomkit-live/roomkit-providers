//! Display only frames that went through a RoomKit video channel.
#![expect(clippy::print_stdout, reason = "report capture mode and controls")]

#[path = "webcam/preview.rs"]
mod preview;

use std::sync::Arc;

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VideoChannel,
    VideoChannelOptions, model::ChannelId, video::VideoJoinOptions,
};
use roomkit_providers_local_video::LocalVideoBackend;
use tokio::sync::watch;

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let Some(options) = preview::Options::parse()? else {
        return Ok(());
    };

    let kit = RoomKit::new(RoomKitOptions::default());
    let camera = Arc::new(LocalVideoBackend::new(options.camera)?);
    let id = ChannelId::new("webcam")?;
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<LocalVideoBackend>::clone(&camera),
        VideoChannelOptions::default(),
    );

    // Keep just the latest processed frame if the display falls behind.
    let (latest, frames) = watch::channel(None);
    channel.add_media_tap(Arc::new(move |_, frame| {
        latest.send_replace(Some(frame));
    }));
    kit.register_channel(channel)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    let session = kit.join(&room.id, &id, VideoJoinOptions::default()).await?;

    let result = if options.check {
        println!("Video session joined. Checking RGB display without opening a camera.");
        preview::check()
    } else {
        println!(
            "Opening camera {}. Press Esc or Ctrl+C to quit.",
            options.camera.device
        );
        async {
            let state = session.state.subscribe();
            camera.start_capture(&session).await?;
            preview::show(&options, frames, state).await
        }
        .await
    };
    let left = kit.leave(&session).await;
    kit.close().await?;
    left?;
    result
}
