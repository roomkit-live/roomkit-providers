use super::{
    connection::{State, signaled},
    lock, media, video,
};
use roomkit::ChannelError;
use rtc::rtp_transceiver::rtp_sender::RtpCodecKind;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::mpsc;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent},
    media_stream::track_remote::TrackRemote,
    peer_connection::{PeerConnectionEventHandler, RTCIceGatheringState, RTCPeerConnectionState},
};

pub(super) struct Events {
    state: Weak<State>,
    notices: Mutex<Option<mpsc::Receiver<String>>>,
}
impl Events {
    pub(super) fn new(state: &Arc<State>, notices: mpsc::Receiver<String>) -> Self {
        Self {
            state: Arc::downgrade(state),
            notices: Mutex::new(Some(notices)),
        }
    }
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Events {
    async fn on_ice_gathering_state_change(&self, status: RTCIceGatheringState) {
        if status == RTCIceGatheringState::Complete
            && let Some(state) = self.state.upgrade()
        {
            state.gathered.send_replace(true);
        }
    }
    async fn on_connection_state_change(&self, status: RTCPeerConnectionState) {
        if let Some(state) = self.state.upgrade() {
            #[expect(
                clippy::wildcard_enum_match_arm,
                reason = "other peer states have no lifecycle action"
            )]
            match status {
                RTCPeerConnectionState::Connected => {
                    state.ready.send_replace(true);
                }
                RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed => state.stop(),
                _ => (),
            }
        }
    }
    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        if let Some(state) = self.state.upgrade() {
            let kind = track.kind().await;
            tokio::spawn(async move {
                if kind == RtpCodecKind::Audio {
                    state.run(media::receive(&state, track)).await;
                } else if let Some(video) = state.section(&track).await {
                    state.run(video::receive(&state, video, track)).await;
                }
            });
        }
    }
    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let receiver = lock(&self.notices).take();
        tokio::spawn(async move {
            if let Some(rx) = receiver {
                state.run(messages(channel, rx)).await;
            } else {
                tokio::select! { _ = channel.close() => (), () = signaled(&state.stopping) => () }
            }
        });
    }
}

async fn messages(
    channel: Arc<dyn DataChannel>,
    mut rx: mpsc::Receiver<String>,
) -> Result<(), ChannelError> {
    let mut open = false;
    loop {
        tokio::select! {
            event = channel.poll() => match event {
                Some(DataChannelEvent::OnOpen) => open = true,
                None | Some(DataChannelEvent::OnClose | DataChannelEvent::OnError) => return Ok(()),
                _ => (),
            },
            message = rx.recv(), if open => {
                let Some(message) = message else { return Ok(()) };
                channel.send_text(&message).await?;
            }
        }
    }
}
