//! Local webcam capture for RoomKit video channels.
mod backend;
mod capture;
mod device;

pub use backend::LocalVideoBackend;

/// Camera index and requested capture mode. The actual size travels with each frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalVideoOptions {
    /// Camera index, zero by default.
    pub device: u32,
    /// Requested frames per second, 30 by default.
    pub fps: u32,
    /// Requested width in pixels, 640 by default.
    pub width: u32,
    /// Requested height in pixels, 480 by default.
    pub height: u32,
}

impl Default for LocalVideoOptions {
    fn default() -> Self {
        Self {
            device: 0,
            fps: 30,
            width: 640,
            height: 480,
        }
    }
}

#[cfg(test)]
mod tests;
