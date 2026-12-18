//! Display the latest post-filter camera frame without slowing down capture.
use super::{ChannelError, Duration, VideoChannel};
use minifb::{Key, Window, WindowOptions};
use roomkit::video::VideoFrame;
use tokio::sync::watch;

pub(super) fn subscribe(channel: &VideoChannel) -> watch::Receiver<Option<VideoFrame>> {
    let (send, receive) = watch::channel(None);
    channel.add_media_tap(std::sync::Arc::new(move |_, frame| {
        send.send_replace(Some(frame));
    }));
    receive
}

pub(super) async fn show(
    mut frames: Option<watch::Receiver<Option<VideoFrame>>>,
) -> Result<(), ChannelError> {
    let Some(ref mut frames) = frames else {
        return std::future::pending().await;
    };
    let mut window = None;
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
        tick.tick().await;
        if frames.has_changed()? {
            let Some(frame) = frames.borrow_and_update().clone() else {
                continue;
            };
            let (w, h) = (frame.width as usize, frame.height as usize);
            if window.is_none() {
                let mut display = Window::new(
                    "RoomKit recording | Esc to stop",
                    w,
                    h,
                    WindowOptions::default(),
                )?;
                display.set_target_fps(0);
                window = Some(display);
            }
            let pixels: Vec<_> = frame
                .data
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[red, green, blue]| u32::from_be_bytes([0, red, green, blue]))
                .collect();
            if let Some(display) = &mut window {
                display.update_with_buffer(&pixels, w, h)?;
            }
        } else if let Some(display) = &mut window {
            display.update();
        }
        if window
            .as_ref()
            .is_some_and(|w| !w.is_open() || w.is_key_down(Key::Escape))
        {
            return Ok(());
        }
    }
}
