//! Only the host selects the camera. RoomKit Tools owns capture and cleanup.
use roomkit_ai::{AiImagePart, ToolError};
use roomkit_tools_desktop::{CameraCaptureInput, CameraCaptureTool, DesktopBackend};
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub(super) struct Snapshot {
    backend: Arc<dyn DesktopBackend>,
    device: u32,
    active: Mutex<()>,
}

impl Snapshot {
    pub(super) fn new(backend: Arc<dyn DesktopBackend>, device: u32) -> Self {
        Self {
            backend,
            device,
            active: Mutex::new(()),
        }
    }

    pub(super) async fn take(&self) -> Result<AiImagePart, ToolError> {
        let _active = self
            .active
            .try_lock()
            .map_err(|_| ToolError::failed("A webcam capture is already in progress."))?;
        let cancel = CancellationToken::new();
        let _cancel_on_drop = cancel.clone().drop_guard();
        // Linux indices refer to device nodes, including gaps for metadata devices.
        #[cfg(target_os = "linux")]
        let camera = format!("/dev/video{}", self.device);
        #[cfg(not(target_os = "linux"))]
        let camera = self.camera_id(&cancel).await?;
        let result = CameraCaptureTool::new(Arc::clone(&self.backend))
            .call(
                CameraCaptureInput {
                    camera: Some(camera),
                },
                &cancel,
            )
            .await
            .map_err(|error| ToolError::failed(error.to_string()))?;
        let image = result.data.image;
        Ok(AiImagePart {
            url: image.data_url(),
            mime_type: Some(image.mime_type.as_str().to_owned()),
        })
    }

    #[cfg(not(target_os = "linux"))]
    async fn camera_id(&self, cancel: &CancellationToken) -> Result<String, ToolError> {
        use roomkit_tools_desktop::{CameraListInput, CameraListTool};
        let list = CameraListTool::new(Arc::clone(&self.backend))
            .call(CameraListInput {}, cancel)
            .await
            .map_err(|error| ToolError::failed(error.to_string()))?;
        list.data
            .cameras
            .into_iter()
            .nth(self.device as usize)
            .map(|camera| camera.id)
            .ok_or_else(|| ToolError::failed("The selected camera is not connected."))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use roomkit_tools_desktop::{CameraCaptureResult, DesktopFuture};
    use tokio::sync::mpsc;

    #[derive(Debug)]
    struct Camera {
        pending: mpsc::Sender<CancellationToken>,
        photo: fn() -> DesktopFuture<'static, CameraCaptureResult>,
    }

    impl DesktopBackend for Camera {
        fn capture_camera<'a>(
            &'a self,
            args: CameraCaptureInput,
            cancel: &'a CancellationToken,
        ) -> DesktopFuture<'a, CameraCaptureResult> {
            assert_eq!(args.camera.as_deref(), Some("/dev/video2"));
            if self.pending.try_send(cancel.clone()).is_ok() {
                return Box::pin(std::future::pending());
            }
            (self.photo)()
        }
    }

    #[tokio::test]
    async fn cancelling_capture_releases_the_camera_for_the_next_question() {
        let (sender, mut receiver) = mpsc::channel(1);
        let camera = Camera {
            pending: sender,
            photo: || {
                Box::pin(async {
                    Ok(serde_json::from_value(serde_json::json!({
                        "text": "Photo",
                        "data": {
                            "camera": "Camera", "original_width": 1, "original_height": 1,
                            "width": 1, "height": 1, "resized": false,
                            "image": {"mime_type": "image/jpeg", "base64": "AQID"}
                        }
                    }))
                    .unwrap())
                })
            },
        };
        let snapshot = Snapshot::new(Arc::new(camera), 2);
        let mut capture = Box::pin(snapshot.take());
        assert!(futures_util::poll!(capture.as_mut()).is_pending());
        let token = receiver.try_recv().unwrap();
        assert!(!token.is_cancelled());
        assert!(snapshot.take().await.is_err());
        drop(capture);
        assert!(token.is_cancelled());
        drop(receiver);
        let image = snapshot.take().await.unwrap();
        assert_eq!(image.mime_type.as_deref(), Some("image/jpeg"));
        assert_eq!(image.url, "data:image/jpeg;base64,AQID");
    }

    #[derive(Debug)]
    struct Unavailable;
    impl DesktopBackend for Unavailable {}

    #[tokio::test]
    async fn capture_failure_preserves_the_tools_explanation_for_the_model() {
        let expected = CameraCaptureTool::new(Arc::new(Unavailable))
            .call(
                CameraCaptureInput {
                    camera: Some("/dev/video2".into()),
                },
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let snapshot = Snapshot::new(Arc::new(Unavailable), 2);
        let Err(ToolError::Failed(message)) = snapshot.take().await else {
            panic!("the model should receive the capture failure");
        };
        assert_eq!(message, expected.to_string());
    }
}
