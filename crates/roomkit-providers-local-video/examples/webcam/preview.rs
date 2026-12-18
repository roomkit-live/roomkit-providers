use std::time::{Duration, Instant};

use minifb::{Key, Window, WindowOptions};
use roomkit::{
    ChannelError,
    video::{VideoFrame, VideoSessionState},
};
use roomkit_providers_local_video::LocalVideoOptions;
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct Options {
    pub(super) camera: LocalVideoOptions,
    pub(super) check: bool,
    pub(super) detection: super::DetectionOptions,
    headless: bool,
    limit: Option<u32>,
}

impl Options {
    pub(super) fn parse() -> Result<Option<Self>, ChannelError> {
        let mut args = std::env::args().skip(1);
        let mut options = Self::default();
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} requires a value"));
            match arg.as_str() {
                "--device" => options.camera.device = value()?.parse()?,
                "--width" => options.camera.width = value()?.parse()?,
                "--height" => options.camera.height = value()?.parse()?,
                "--fps" => options.camera.fps = value()?.parse()?,
                "--detector" => options.detection.kind = Some(value()?),
                "--model" => options.detection.path = Some(value()?.into()),
                "--every" => options.detection.every = Some(value()?.parse()?),
                "--confidence" => options.detection.threshold = Some(value()?.parse()?),
                "--track" => options.detection.track = true,
                "--blur-faces" => options.detection.blur_faces = true,
                "--censor" => options.detection.censor = Some(value()?),
                "--watermark" => options.detection.watermark = Some(value()?),
                "--headless" => options.headless = true,
                "--check" => options.check = true,
                "--frames" => {
                    let n = value()?.parse()?;
                    if n == 0 {
                        return Err("--frames must be positive".into());
                    }
                    options.limit = Some(n);
                }
                "--help" | "-h" => {
                    println!(
                        "webcam [--device N] [--width W --height H --fps F] [--headless] [--frames N] [--check] [--watermark TEXT]\n       [--detector yolo26|rf-detr|yunet --model PATH [--every N] [--confidence P] [--track] [--blur-faces] [--censor LABEL]]"
                    );
                    return Ok(None);
                }
                other => return Err(format!("unknown option {other}").into()),
            }
        }
        Ok(Some(options))
    }
}

fn pixels(rgb: &[u8]) -> Vec<u32> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .map(|&[r, g, b]| u32::from_be_bytes([0, r, g, b]))
        .collect()
}

pub(super) fn check() -> Result<(), ChannelError> {
    if pixels(&[255, 0, 0, 0, 0, 255]) != [0x00ff_0000, 0x0000_00ff] {
        return Err("unexpected RGB pixel order".into());
    }
    Ok(())
}

pub(super) async fn show(
    options: &Options,
    mut frames: watch::Receiver<Option<VideoFrame>>,
    mut state: watch::Receiver<VideoSessionState>,
) -> Result<(), ChannelError> {
    let mut window: Option<Window> = None;
    let mut image = Vec::new();
    let mut size = (0, 0);
    let mut count = 0;
    let mut last = Instant::now();
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        tokio::select! {
            result = &mut interrupt => { result?; break; }
            result = state.changed() => {
                if result.is_err() || *state.borrow() == VideoSessionState::Ended {
                    return Err("camera disconnected".into());
                }
            }
            () = tokio::time::sleep(Duration::from_millis(30)) => {
                if last.elapsed() > Duration::from_secs(10) {
                    return Err("no camera frames received for ten seconds".into());
                }
            }
            result = frames.changed() => {
                result?;
                let Some(frame) = frames.borrow_and_update().clone() else { continue };
                last = Instant::now();
                count += 1;
                if count == 1 {
                    println!("RoomKit received {}x{} {}.", frame.width, frame.height, frame.codec);
                    if !options.headless {
                        window = Some(create_window(&frame)?);
                    }
                }
                if window.is_some() {
                    image = pixels(&frame.data);
                    size = (frame.width as usize, frame.height as usize);
                }
            }
        }
        if let Some(display) = window.as_mut() {
            display.update_with_buffer(&image, size.0, size.1)?;
        }
        if options.limit == Some(count) {
            break;
        }
        if window
            .as_ref()
            .is_some_and(|w| !w.is_open() || w.is_key_down(Key::Escape))
        {
            break;
        }
    }
    println!("Received {count} frames from the RoomKit channel.");
    Ok(())
}

fn create_window(frame: &VideoFrame) -> Result<Window, ChannelError> {
    let mut window = Window::new(
        "RoomKit webcam | Esc to quit",
        frame.width as usize,
        frame.height as usize,
        WindowOptions {
            resize: true,
            ..WindowOptions::default()
        },
    )?;
    window.set_target_fps(0);
    Ok(window)
}
