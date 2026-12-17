//! The camera room produces detections. The voice room can only read counts.
mod history;
#[cfg(test)]
mod tests;

use history::History;
use roomkit::{
    ChannelError, VideoChannelOptions,
    video::{
        FilterContext, VideoFilterProvider, VideoFrame, VideoPipelineConfig, VideoSession,
        VideoSessionState,
    },
};
use roomkit_ai::{ToolError, ToolResult};
use roomkit_providers_object_detection::{ObjectDetectorConfig, OnnxObjectDetectorFilter};
use std::{
    collections::HashMap,
    env,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::time::Instant;

pub(super) struct Monitor {
    detector: Box<dyn VideoFilterProvider>,
    views: Mutex<HashMap<String, History>>,
    profiling: bool,
}

impl Monitor {
    pub(super) fn load(profiling: bool) -> Result<Arc<Self>, ChannelError> {
        let path = env::var_os("VISION_PEOPLE_MODEL")
            .filter(|s| !s.is_empty())
            .ok_or("set VISION_PEOPLE_MODEL to the local YOLO26n ONNX file")?;
        Self::with_model(path.into(), profiling)
    }

    pub(super) fn with_model(
        path: std::path::PathBuf,
        profiling: bool,
    ) -> Result<Arc<Self>, ChannelError> {
        let mut config = ObjectDetectorConfig::yolo26(path);
        config.classes = Some(["person".into()].into());
        Ok(Arc::new(Self {
            detector: Box::new(OnnxObjectDetectorFilter::new(config)?.with_tracking()),
            views: Mutex::default(),
            profiling,
        }))
    }

    pub(super) fn options(self: &Arc<Self>) -> VideoChannelOptions {
        VideoChannelOptions {
            pipeline: Some(VideoPipelineConfig {
                filters: vec![Arc::<Self>::clone(self)],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn views(&self) -> MutexGuard<'_, HashMap<String, History>> {
        self.views.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn answer(&self, session: &VideoSession) -> Result<ToolResult, ToolError> {
        if *session.state.borrow() != VideoSessionState::Active {
            return Err(ToolError::failed("The camera is not active."));
        }
        let report = self
            .views()
            .get(&session.id)
            .and_then(|view| view.report(Instant::now()))
            .ok_or_else(|| ToolError::failed("No fresh confirmed person count is available."))?;
        if self.profiling {
            println!("Webcam | assistant requested a person count");
        }
        Ok(ToolResult::Text(report))
    }

    fn inspect(
        &self,
        frame: &VideoFrame,
        ctx: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        let now = Instant::now();
        if self
            .views()
            .get(&ctx.session_id)
            .is_some_and(|view| !view.due(now))
        {
            return Ok(frame.clone());
        }
        // Let the provider publish category and track events normally. Only
        // the IDs of this successful observation contribute to the count.
        let output = self.detector.filter(frame, ctx)?;
        let detections = ctx
            .metadata
            .get("detections")
            .and_then(serde_json::Value::as_array)
            .ok_or("missing person detections")?;
        let ids = detections
            .iter()
            .filter(|hit| hit["label"] == "person")
            .map(|hit| hit["track_id"].as_u64().ok_or("missing person track"))
            .collect::<Result<_, _>>()?;
        let change = self
            .views()
            .entry(ctx.session_id.clone())
            .or_default()
            .observe(now, ids);
        if self.profiling
            && let Some(count) = change
        {
            println!(
                "Webcam | confirmed people={count} frame={} inference_ms={}",
                frame.sequence,
                now.elapsed().as_millis()
            );
        }
        Ok(output)
    }
}

impl VideoFilterProvider for Monitor {
    fn name(&self) -> &'static str {
        "visible_people"
    }

    fn filter(
        &self,
        frame: &VideoFrame,
        ctx: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        let result = self.inspect(frame, ctx);
        if result.is_err() {
            self.reset_session(&ctx.session_id);
        }
        result
    }

    fn reset_session(&self, id: &str) {
        self.views().remove(id);
        self.detector.reset_session(id);
    }

    fn reset(&self) {
        self.views().clear();
        self.detector.reset();
    }

    fn close(&self) -> Result<(), ChannelError> {
        self.views().clear();
        self.detector.close()
    }
}
