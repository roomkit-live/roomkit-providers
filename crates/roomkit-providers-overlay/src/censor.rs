//! Black out frames based on labels from an upstream detector or vision provider.
use roomkit::{
    ChannelError,
    video::{FilterContext, VideoFilterProvider, VideoFrame},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, PoisonError},
};

/// Settings for [`CensorVideoFilter`].
#[derive(Clone, Debug)]
pub struct CensorVideoFilterOptions {
    /// Replacement mode. As in Python, all replacements currently render black.
    pub replacement: String,
    /// Number of additional frames to mask after the blocked labels disappear.
    pub grace_frames: u32,
}

impl Default for CensorVideoFilterOptions {
    fn default() -> Self {
        Self {
            replacement: "black".into(),
            grace_frames: 0,
        }
    }
}

/// Replace a frame with black RGB24 pixels while any blocked label is present.
/// Install after the detector. Frames before the first detection remain visible.
#[derive(Debug)]
pub struct CensorVideoFilter {
    blocked: HashSet<String>,
    options: CensorVideoFilterOptions,
    remaining: Mutex<HashMap<String, u32>>,
}

impl CensorVideoFilter {
    /// Match complete labels case-insensitively. Each source has its own grace period.
    #[must_use]
    pub fn new(blocked_labels: HashSet<String>, options: CensorVideoFilterOptions) -> Self {
        Self {
            blocked: blocked_labels
                .into_iter()
                .map(|label| label.to_lowercase())
                .collect(),
            options,
            remaining: Mutex::default(),
        }
    }

    fn remaining(&self) -> std::sync::MutexGuard<'_, HashMap<String, u32>> {
        self.remaining
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn should_mask(&self, context: &FilterContext) -> bool {
        let blocked = context
            .labels_detected
            .iter()
            .any(|label| self.blocked.contains(&label.to_lowercase()));
        if self.options.grace_frames == 0 {
            return blocked;
        }
        let mut remaining = self.remaining();
        if blocked {
            remaining.insert(context.session_id.clone(), self.options.grace_frames);
            return true;
        }
        let Some(left) = remaining.get_mut(&context.session_id) else {
            return false;
        };
        *left -= 1;
        if *left == 0 {
            remaining.remove(&context.session_id);
        }
        true
    }
}

impl VideoFilterProvider for CensorVideoFilter {
    fn name(&self) -> &'static str {
        "censor"
    }

    fn filter(
        &self,
        frame: &VideoFrame,
        context: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        context.censoring = self.should_mask(context);
        if !context.censoring {
            return Ok(frame.clone());
        }
        // The pipeline forwards its input on error. Use a black pixel for
        // impossible dimensions instead of forwarding a blocked frame.
        let pixels = u64::from(frame.width) * u64::from(frame.height);
        let (width, height, len) = if pixels > 0
            && (pixels <= 8192 * 4320 || pixels <= frame.data.len() as u64)
            && let Some(bytes) = pixels.checked_mul(3).and_then(|n| usize::try_from(n).ok())
            && isize::try_from(bytes).is_ok()
        {
            (frame.width, frame.height, bytes)
        } else {
            (1, 1, 3)
        };
        Ok(VideoFrame {
            width,
            height,
            codec: "raw_rgb24".into(),
            data: vec![0; len].into(),
            ..frame.clone()
        })
    }

    fn reset_session(&self, session_id: &str) {
        self.remaining().remove(session_id);
    }

    fn reset(&self) {
        self.remaining().clear();
    }

    fn close(&self) -> Result<(), ChannelError> {
        self.reset();
        Ok(())
    }
}
