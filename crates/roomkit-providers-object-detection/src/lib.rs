//! In-process object detection for raw RGB video using ONNX Runtime.
mod coco;
mod inference;
mod overlay;
mod privacy;
mod yunet;
pub use yunet::YuNetConfig;
#[cfg(test)]
mod tests;
mod tracking;

use roomkit::{
    ChannelError,
    model::Metadata,
    video::{FilterContext, VideoFilterProvider, VideoFrame},
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// Options for the ONNX Community `pixel_values` / `pred_boxes` / `logits` contract.
#[derive(Debug, Clone)]
pub struct ObjectDetectorConfig {
    /// Local ONNX path. Loading a filter never downloads weights.
    pub model_path: PathBuf,
    /// Square input resolution.
    pub side: u32,
    /// One entry per logit, with absent labels for unused class ids.
    pub labels: Vec<Option<String>>,
    /// Minimum score to keep, inclusive.
    pub confidence: f64,
    /// Optional subset of labels, matched in lowercase.
    pub classes: Option<HashSet<String>>,
    /// Inspect the first frame of each session and every Nth frame thereafter.
    pub every_n_frames: u32,
    /// Paint the detections on the returned frame.
    pub draw_boxes: bool,
    /// Number of CPU workers used for inference.
    pub num_threads: usize,
}

impl ObjectDetectorConfig {
    /// `YOLO26n` export with 80 dense COCO logits.
    pub fn yolo26(model_path: impl Into<PathBuf>) -> Self {
        Self {
            model_path: model_path.into(),
            side: 640,
            labels: coco::COCO.iter().map(|(_, s)| Some((*s).into())).collect(),
            confidence: 0.5,
            classes: None,
            every_n_frames: 1,
            draw_boxes: false,
            num_threads: 2,
        }
    }

    /// RF-DETR Nano export with 91 sparse COCO logits.
    pub fn rf_detr_nano(model_path: impl Into<PathBuf>) -> Self {
        let mut labels = vec![None; 91];
        for (id, name) in coco::COCO {
            if let Some(slot) = labels.get_mut(id) {
                *slot = Some(name.to_owned());
            }
        }
        Self {
            side: 384,
            labels,
            ..Self::yolo26(model_path)
        }
    }

    fn validate(&self) -> Result<(), ChannelError> {
        if self.model_path.as_os_str().is_empty()
            || self.labels.iter().flatten().next().is_none()
            || self.labels.iter().flatten().any(|s| s.trim().is_empty())
        {
            return Err("provide an ONNX path and nonempty class names".into());
        }
        if !(0.0..=1.0).contains(&self.confidence)
            || self.every_n_frames == 0
            || self.num_threads == 0
            || !(1..=4096).contains(&self.side)
        {
            return Err("expected confidence in [0,1], positive frame and thread counts and input side 1..4096".into());
        }
        Ok(())
    }
}

struct Hit {
    label: String,
    confidence: f64,
    pixels: [u32; 4],
    track_id: Option<u64>,
}

impl Hit {
    fn metadata(&self) -> Metadata {
        let mut data = Metadata::from_iter([
            ("label".into(), json!(self.label)),
            ("confidence".into(), json!(self.confidence)),
            ("box".into(), json!(self.pixels)),
        ]);
        if let Some(id) = self.track_id {
            data.insert("track_id".into(), json!(id));
        }
        data
    }
}

#[derive(Default)]
struct View {
    tracker: tracking::Tracker,
    labels: HashSet<String>,
    hits: Vec<Hit>,
    remaining: u32,
    size: (u32, u32),
}

impl View {
    fn report(
        &mut self,
        frame: &VideoFrame,
        ctx: &mut FilterContext,
        mut hits: Vec<Hit>,
        tracking: bool,
        blur: bool,
    ) -> Result<(), ChannelError> {
        let size = (frame.width, frame.height);
        // Only commit the next tracks once the entire observation is accepted.
        let mut next = self.tracker.clone();
        let starts =
            (tracking || blur).then(|| next.update(&mut hits, size, frame.sequence, tracking));
        let objects = hits.iter().map(Hit::metadata).collect::<Vec<_>>();
        ctx.report_objects(frame.sequence, &objects, &self.labels)?;
        if let Some(events) = starts {
            ctx.events.extend(events);
        }
        self.tracker = next;
        self.labels.clone_from(&ctx.labels_detected);
        self.hits = hits;
        self.size = size;
        Ok(())
    }
}

type Detect =
    Box<dyn FnMut(&VideoFrame, &ObjectDetectorConfig) -> Result<Vec<Hit>, ChannelError> + Send>;

struct State {
    detect: Option<Detect>,
    views: HashMap<String, View>,
}

/// One local CPU model with an independent sampling schedule and history per camera.
pub struct OnnxObjectDetectorFilter {
    config: ObjectDetectorConfig,
    tracking: bool,
    blur_faces: bool,
    state: Mutex<State>,
}

impl fmt::Debug for OnnxObjectDetectorFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnnxObjectDetectorFilter")
            .field("config", &self.config)
            .field("tracking", &self.tracking)
            .field("blur_faces", &self.blur_faces)
            .finish_non_exhaustive()
    }
}

impl OnnxObjectDetectorFilter {
    /// Load a local model and check its inputs and outputs before opening the camera.
    ///
    /// # Errors
    /// Invalid settings, unreadable weights or incompatible export.
    pub fn new(mut config: ObjectDetectorConfig) -> Result<Self, ChannelError> {
        config.validate()?;
        for label in config.labels.iter_mut().flatten() {
            label.make_ascii_lowercase();
        }
        config.classes = config
            .classes
            .take()
            .filter(|s| !s.is_empty())
            .map(|set| set.into_iter().map(|s| s.to_ascii_lowercase()).collect());
        let detect = inference::load(&config)?;
        Ok(Self::with_engine(config, detect))
    }

    /// Assign a session-local `track_id` to each detection and show it on
    /// drawn boxes. Emit an additional `object_track` event once per new ID.
    /// A track survives up to two missed observations. Matching
    /// uses box motion and category only. IDs are not persistent identities.
    #[must_use]
    pub fn with_tracking(mut self) -> Self {
        self.tracking = true;
        self
    }

    fn with_engine(config: ObjectDetectorConfig, detect: Detect) -> Self {
        Self {
            config,
            tracking: false,
            blur_faces: false,
            state: Mutex::new(State {
                detect: Some(detect),
                views: HashMap::new(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn process(
        &self,
        frame: &VideoFrame,
        ctx: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        let len = frame
            .width
            .checked_mul(frame.height)
            .and_then(|n| n.checked_mul(3));
        if frame.codec != "raw_rgb24"
            || frame.data.is_empty()
            || len.map(|n| n as usize) != Some(frame.data.len())
        {
            return Err("object detection requires a complete raw_rgb24 frame".into());
        }
        let State { detect, views } = &mut *self.state();
        let detect = detect.as_mut().ok_or("object detector is closed")?;
        let view = views.entry(ctx.session_id.clone()).or_default();
        let size = (frame.width, frame.height);
        if view.remaining == 0 || view.size != size {
            let hits = detect(frame, &self.config)?;
            view.report(frame, ctx, hits, self.tracking, self.blur_faces)?;
            view.remaining = self.config.every_n_frames - 1;
        } else {
            view.remaining -= 1;
            ctx.labels_detected.clone_from(&view.labels);
            ctx.metadata.insert(
                "detections".into(),
                json!(view.hits.iter().map(Hit::metadata).collect::<Vec<_>>()),
            );
        }
        let output = if self.blur_faces {
            privacy::blur(frame, &view.tracker)?
        } else {
            frame.clone()
        };
        if self.config.draw_boxes && !view.hits.is_empty() {
            return overlay::draw(&output, &view.hits);
        }
        Ok(output)
    }
}

impl VideoFilterProvider for OnnxObjectDetectorFilter {
    fn name(&self) -> &'static str {
        "onnx_object_detector"
    }

    fn filter(
        &self,
        frame: &VideoFrame,
        ctx: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        match self.process(frame, ctx) {
            // Returning an error here would make the pipeline forward the input.
            Err(error) if self.blur_faces => {
                tracing::warn!(%error, "face blur failed, replacing the frame with black");
                Ok(privacy::black(frame))
            }
            result => result,
        }
    }

    fn reset_session(&self, session_id: &str) {
        self.state().views.remove(session_id);
    }

    fn reset(&self) {
        self.state().views.clear();
    }

    fn close(&self) -> Result<(), ChannelError> {
        let mut state = self.state();
        state.views.clear();
        state.detect = None;
        Ok(())
    }
}
