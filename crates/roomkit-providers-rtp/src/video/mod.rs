//! The two socket pairs share one call lifetime, even when setup fails.
mod backend;
#[cfg(feature = "sip")]
pub(crate) use backend::Combined;
mod output;
mod wire;
pub use backend::{RtpVideoBackend, RtpVideoBackendOptions};

use crate::{ChannelError, Metadata, VoiceBackend, VoiceSession, lock, transport::Sockets};
use aiortp::video::Codec;
use roomkit::video::{
    CallVideoBackend, VideoFrame, VideoFrameOptions, VideoSession, VideoSessionOptions,
    VideoSessionState,
};
use serde_json::json;
use std::sync::{Arc, Mutex, Weak};
use tokio::{sync::oneshot, task::JoinHandle};
use wire::{Receiver, Wire};

pub(crate) enum Config {
    Direct(RtpVideoBackendOptions),
    #[cfg(feature = "sip")]
    Sip(Vec<String>),
}

pub(crate) struct Support {
    pub config: Config,
    facet: Arc<CallVideoBackend>,
    output: Arc<output::Output>,
}

impl Support {
    fn new(owner: Weak<dyn VoiceBackend>, config: Config) -> Self {
        let output = Arc::new(output::Output::default());
        let facet = Arc::new(
            CallVideoBackend::new(owner).with_output(Arc::<output::Output>::clone(&output)),
        );
        Self {
            config,
            facet,
            output,
        }
    }

    pub(crate) async fn direct(
        &self,
        metadata: &mut Metadata,
        port: Option<u16>,
    ) -> Result<Pending, ChannelError> {
        let options = match &self.config {
            Config::Direct(options) => options,
            #[cfg(feature = "sip")]
            Config::Sip(_) => return Err("SIP calls require signaling".into()),
        };
        let remote: (String, u16) = match metadata.remove("video_remote_addr") {
            Some(v) if !v.is_null() => {
                serde_json::from_value(v).map_err(|_| "video_remote_addr must be [host, port]")?
            }
            _ => options
                .video_remote_addr
                .clone()
                .ok_or("missing video_remote_addr")?,
        };
        if matches!(remote.1, 0 | u16::MAX) {
            return Err("invalid video RTP port".into());
        }
        let sockets = Sockets::open(
            &options.video_local_addr,
            &remote,
            options.video_port_allocator,
            port,
        )
        .await?;
        let metadata = Metadata::from_iter([
            ("backend".into(), json!("rtp-av")),
            ("video_remote_addr".into(), json!(remote)),
        ]);
        Pending::open(
            sockets,
            Codec::H264,
            options.video_payload_type,
            options.video_clock_rate,
            metadata,
        )
    }

    pub(crate) fn attach(
        &self,
        voice: &Arc<VoiceSession>,
        pending: Pending,
    ) -> Result<Track, ChannelError> {
        let session = Arc::new(VideoSession::new(
            voice.id.clone(),
            voice.room_id.clone(),
            voice.participant_id.clone(),
            voice.channel_id.clone(),
            VideoSessionOptions {
                state: VideoSessionState::Active,
                metadata: pending.metadata,
                ..Default::default()
            },
        ));
        self.facet.add(voice, Arc::clone(&session))?;
        let link = Arc::new(Link {
            session,
            wire: pending.wire,
            facet: Arc::clone(&self.facet),
        });
        self.output.add(&link);
        let (activate, start) = oneshot::channel();
        let reader = Arc::clone(&link);
        let task = tokio::spawn(async move {
            if start.await.is_ok() {
                reader.run(pending.receiver).await;
            }
        });
        Ok(Track {
            link,
            output: Arc::clone(&self.output),
            task: Mutex::new(Some(task)),
            activate: Mutex::new(Some(activate)),
        })
    }
}

/// The sockets are reserved before the call is made visible to callbacks.
pub(crate) struct Pending {
    wire: Arc<Wire>,
    receiver: Receiver,
    metadata: Metadata,
}

impl Pending {
    pub(crate) fn open(
        sockets: Sockets,
        codec: Codec,
        pt: u8,
        clock: u32,
        mut metadata: Metadata,
    ) -> Result<Self, ChannelError> {
        let addr = sockets.media.local_addr()?;
        metadata.extend([
            ("video_local_addr".into(), json!([addr.ip(), addr.port()])),
            ("payload_type".into(), json!(pt)),
            ("clock_rate".into(), json!(clock)),
            ("video_codec".into(), json!(label(codec))),
        ]);
        let (wire, receiver) = Wire::open(sockets, codec, pt, clock)?;
        Ok(Self {
            wire,
            receiver,
            metadata,
        })
    }
}

fn label(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "h264",
        Codec::Vp8 => "vp8",
        Codec::Vp9 => "vp9",
    }
}

struct Link {
    session: Arc<VideoSession>,
    wire: Arc<Wire>,
    facet: Arc<CallVideoBackend>,
}

impl Link {
    async fn run(&self, mut receiver: Receiver) {
        let mut buf = vec![0; 65536];
        let mut sequence = 0;
        while let Some(batch) = receiver.next(&self.wire, &mut buf).await {
            for (timestamp, unit) in batch.units {
                let frame = VideoFrame::new(
                    unit.data.into(),
                    VideoFrameOptions {
                        codec: label(self.wire.codec).into(),
                        keyframe: unit.keyframe,
                        timestamp_ms: Some(
                            f64::from(timestamp) * 1000.0 / f64::from(self.wire.clock),
                        ),
                        sequence,
                        ..Default::default()
                    },
                );
                if let Ok(frame) = frame {
                    self.facet.deliver(&self.session, &frame);
                    sequence += 1;
                }
            }
        }
    }
}

pub(crate) struct Track {
    link: Arc<Link>,
    output: Arc<output::Output>,
    task: Mutex<Option<JoinHandle<()>>>,
    activate: Mutex<Option<oneshot::Sender<()>>>,
}

impl Track {
    #[cfg(feature = "sip")]
    pub(crate) fn format(&self) -> (u8, Codec) {
        (self.link.wire.pt, self.link.wire.codec)
    }

    #[cfg(feature = "sip")]
    pub(crate) fn retarget(&self, peer: std::net::SocketAddr) -> Result<(), ChannelError> {
        self.link.wire.retarget(peer)
    }

    pub(crate) fn ready(&self) {
        self.link.facet.ready(&self.link.session);
        if let Some(start) = lock(&self.activate).take() {
            let _ = start.send(());
        }
    }

    pub(crate) fn stop(&self) -> Option<JoinHandle<()>> {
        let task = lock(&self.task).take()?;
        self.output.remove(&self.link);
        self.link.wire.close();
        task.abort();
        self.link.facet.ended(&self.link.session);
        Some(task)
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        drop(self.stop());
    }
}
