//! Offline checks only. No pairing, contacts, external relay, microphone or model.
use std::{sync::Arc, time::Duration};

use roomkit::model::{ChannelId, ChannelType, InboundMessage, RoomId, TextContent};
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, ProcessInboundOptions, RoomKit, RoomKitOptions,
};
use roomkit_ai::testing::{ScriptedProvider, ScriptedRound};
use roomkit_ai::{AiChannel, AiChannelOptions, ToolEntry};
use roomkit_tools_core::ToolError;
use roomkit_tools_roomkit::{TelephonyCall, TelephonyGetCallStatus, TelephonyHangup};
use roomkit_tools_telephony::{
    CallInfo, CallState, TelephonyBackend, TelephonyCallInput, TelephonyCallTool, TelephonyFuture,
    TelephonyGetCallStatusInput, TelephonyGetCallStatusTool, TelephonyHangupInput,
    TelephonyHangupTool, TelephonyScope,
};
use tokio::{net::UdpSocket, sync::OnceCell, time::timeout};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    TokioRuntime, async_channel,
    test_support::CallFixture,
    voip::{CallHandle, transport::connect_relay_media},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

// A single scripted request. The fixture owns the entire client and rejects external I/O.
// No voice agent runs here. The synthetic peer never answers.
struct TestLine {
    fixture: CallFixture,
    call: OnceCell<Option<CallHandle>>,
    ended: OnceCell<CallState>,
}

impl std::fmt::Debug for TestLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestLine")
    }
}

fn refuse() -> ToolError {
    ToolError::AccessRefused("outside the test scenario".into())
}

impl TestLine {
    async fn new() -> Result<Self> {
        Ok(Self {
            fixture: CallFixture::new().await?,
            call: OnceCell::new(),
            ended: OnceCell::new(),
        })
    }

    fn check(scope: &TelephonyScope, request_ids: &[&str]) -> std::result::Result<(), ToolError> {
        if scope.room_id != "lab"
            || scope.caller_id != "assistant"
            || !request_ids.contains(&scope.request_id.as_str())
        {
            return Err(refuse());
        }
        Ok(())
    }

    fn sent(&self, action: &str) -> Result<usize> {
        Ok(self
            .fixture
            .outgoing_stanzas()?
            .iter()
            .filter(|n| n.as_node_ref().get_optional_child(action).is_some())
            .count())
    }

    fn snapshot(&self) -> std::result::Result<CallInfo, ToolError> {
        let call = self.call.get().ok_or_else(refuse)?;
        let status = match (self.ended.get(), call) {
            (Some(state), _) => *state,
            (None, Some(handle)) if handle.media_connected() => CallState::Answered,
            (None, Some(handle)) if handle.phase().is_some() => CallState::Dialing,
            _ => CallState::Unknown,
        };
        Ok(CallInfo {
            call_id: "test-call".into(),
            status,
            reply: None,
        })
    }
}

impl TelephonyBackend for TestLine {
    fn dial<'a>(
        &'a self,
        scope: &'a TelephonyScope,
        input: &'a TelephonyCallInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, CallInfo> {
        Box::pin(async move {
            Self::check(scope, &["dial"])?;
            if input.contact.as_deref() != Some("Test")
                || input.phone_number.is_some()
                || input.goal != "Test signaling"
            {
                return Err(refuse());
            }
            self.call
                .get_or_init(|| async {
                    let peer = self.fixture.cache_peer_phone("12025550123").await;
                    let (_write, mic) = async_channel::bounded::<Vec<i16>>(2);
                    let (speaker, _read) = async_channel::bounded::<Vec<i16>>(2);
                    self.fixture
                        .client()
                        .voip()
                        .call(&peer)
                        .audio_opus(mic, speaker)
                        .start()
                        .await
                        .ok()
                })
                .await;
            self.snapshot()
        })
    }

    fn get_call_status<'a>(
        &'a self,
        scope: &'a TelephonyScope,
        input: &'a TelephonyGetCallStatusInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, CallInfo> {
        Box::pin(async move {
            Self::check(scope, &["check", "final"])?;
            if input.call_id != "test-call" {
                return Err(refuse());
            }
            self.snapshot()
        })
    }

    fn hangup<'a>(
        &'a self,
        scope: &'a TelephonyScope,
        input: &'a TelephonyHangupInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, CallInfo> {
        Box::pin(async move {
            Self::check(scope, &["stop"])?;
            if input.call_id != "test-call" {
                return Err(refuse());
            }
            let handle = self
                .call
                .get()
                .and_then(Option::as_ref)
                .ok_or_else(refuse)?;
            self.ended
                .get_or_init(|| async {
                    let outcome = handle.terminate().await;
                    handle.wait_ended().await;
                    if outcome.peer_notified() {
                        CallState::Cancelled
                    } else {
                        CallState::Unknown
                    }
                })
                .await;
            self.snapshot()
        })
    }
}

#[tokio::test]
async fn roomkit_dials_checks_and_cancels_an_unanswered_call() -> Result {
    let line = Arc::new(TestLine::new().await?);
    let backend: Arc<dyn TelephonyBackend> = line.clone();
    let tools = vec![
        ToolEntry::Tool(Arc::new(TelephonyCall::new(TelephonyCallTool::new(
            backend.clone(),
        )))),
        ToolEntry::Tool(Arc::new(TelephonyGetCallStatus::new(
            TelephonyGetCallStatusTool::new(backend.clone()),
        ))),
        ToolEntry::Tool(Arc::new(TelephonyHangup::new(TelephonyHangupTool::new(
            backend,
        )))),
    ];
    let id = r#"{"call_id":"test-call"}"#;
    let model = ScriptedProvider::new([
        ScriptedRound::calling(
            "",
            [(
                "dial",
                "telephony_call",
                r#"{"contact":"Test","goal":"Test signaling"}"#,
            )],
        ),
        ScriptedRound::calling("", [("check", "telephony_get_call_status", id)]),
        ScriptedRound::calling("", [("stop", "telephony_hangup", id)]),
        ScriptedRound::calling("", [("final", "telephony_get_call_status", id)]),
        ScriptedRound::answering("Done"),
    ]);
    let kit = RoomKit::new(RoomKitOptions::default());
    let room = RoomId::new("lab")?;
    let agent = ChannelId::new("assistant")?;
    let chat = ChannelId::new("chat")?;
    kit.register_channel(RecordingTransport::new(
        chat.clone(),
        ChannelType::WEBSOCKET,
        RecordingTransportOptions::default(),
    ))?;
    kit.register_channel(AiChannel::new(
        agent.clone(),
        model.clone(),
        AiChannelOptions {
            tools,
            ..Default::default()
        },
    )?)?;
    kit.create_room(CreateRoomOptions {
        room_id: Some(room.clone()),
        ..Default::default()
    })
    .await?;
    for channel in [&chat, &agent] {
        kit.attach_channel(&room, channel, AttachChannelOptions::default())
            .await?;
    }

    let turn = async {
        let result = kit
            .process_inbound(
                InboundMessage::new(chat, "owner", TextContent::new("Run the test.")),
                ProcessInboundOptions {
                    room_id: Some(room),
                    ..Default::default()
                },
            )
            .await?;
        assert!(result.error.is_none(), "{result:?}");
        roomkit::testing::idle(&kit).await;
        kit.close().await?;
        Result::Ok(())
    };
    let observe = async {
        let offer = line.fixture.next_offer().await?;
        let node = offer.stanza().as_node_ref();
        let body = node.get_optional_child("offer").unwrap();
        assert!(body.get_optional_child("audio").is_some());
        assert!(body.get_optional_child("video").is_none());
        assert!(body.get_optional_child("destination").is_some());
        offer.complete()?;
        Result::Ok(())
    };
    timeout(Duration::from_secs(15), async {
        tokio::try_join!(turn, observe)
    })
    .await??;
    let requests = model.requests();
    assert_eq!(requests.len(), 5);
    let receipts = requests
        .last()
        .unwrap()
        .messages
        .iter()
        .flat_map(|message| message.tool_results())
        .map(|part| {
            assert!(!part.is_error, "{part:?}");
            serde_json::from_str::<CallInfo>(&part.as_text()).unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        receipts.iter().map(|r| r.status).collect::<Vec<_>>(),
        [
            CallState::Dialing,
            CallState::Dialing,
            CallState::Cancelled,
            CallState::Cancelled
        ]
    );
    assert!(
        receipts
            .iter()
            .all(|r| r.call_id == "test-call" && r.reply.is_none())
    );
    let call = line.call.get().unwrap().as_ref().unwrap();
    assert!(line.fixture.call_snapshot(call.call_id()).is_none());
    assert_eq!(line.sent("offer")?, 1);
    assert!(line.sent("terminate")? > 0);
    line.fixture.shutdown().await
}

// Signaling can work even if native relay setup fails before the first packet.
#[tokio::test]
async fn relay_starts_dtls_on_loopback() -> Result {
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    let connect = connect_relay_media(socket.local_addr()?, Arc::new(TokioRuntime));
    let mut packet = [0u8; 2048];
    tokio::select! {
        result = connect => {
            result?;
            panic!("unexpected connection to a passive socket");
        }
        packet_read = timeout(Duration::from_secs(5), socket.recv_from(&mut packet)) => {
            let (size, from) = packet_read??;
            assert!(from.ip().is_loopback() && size > 13);
            assert_eq!(packet[0], 22, "DTLS handshake");
            assert_eq!(packet[13], 1, "ClientHello");
        }
    }
    Ok(())
}

// Exercise the same PCM dimensions used by the call, independently of signaling.
#[test]
fn three_roomkit_chunks_make_one_opus_frame() -> Result {
    use roomkit::voice::{AudioChunk, AudioFrame, AudioFrameOptions};
    use whatsapp_rust::voip::audio::{
        WA_FRAME_SAMPLES, WA_SAMPLE_RATE, WaOpusDecoder, WaOpusEncoder,
    };

    let mut samples = Vec::new();
    for _ in 0..3 {
        // 20 ms of non-silent synthetic audio at the RoomKit defaults.
        let data: Vec<u8> = (0..320)
            .map(|n| if n % 40 < 20 { 5000_i16 } else { -5000_i16 })
            .flat_map(i16::to_le_bytes)
            .collect();
        let chunk = AudioChunk::new(data.into());
        assert_eq!(chunk.sample_rate, WA_SAMPLE_RATE);
        assert_eq!(chunk.channels, 1);
        assert_eq!(chunk.format, "pcm_s16le");
        let (pairs, trailing) = chunk.data.as_chunks::<2>();
        assert!(trailing.is_empty());
        samples.extend(pairs.iter().copied().map(i16::from_le_bytes));
    }
    assert_eq!(samples.len(), WA_FRAME_SAMPLES);
    let packet = WaOpusEncoder::new()?.encode(&samples)?;
    let mut decoder = WaOpusDecoder::new()?;
    let pcm = decoder.decode(&packet)?;
    assert_eq!(pcm.len(), WA_FRAME_SAMPLES);
    assert!(pcm.iter().any(|x| x.unsigned_abs() > 100));
    let bytes: Vec<u8> = pcm.iter().copied().flat_map(i16::to_le_bytes).collect();
    let inbound = AudioFrame::new(bytes.into(), AudioFrameOptions::default())?;
    assert_eq!(inbound.sample_rate, WA_SAMPLE_RATE);
    assert_eq!(inbound.data.len(), 1920);
    Ok(())
}

#[tokio::test]
async fn failed_submission_is_not_redialed_or_exposed_to_another_room() -> Result {
    let line = Arc::new(TestLine::new().await?);
    let dial = TelephonyCallTool::new(line.clone());
    let scope = TelephonyScope {
        room_id: "lab".into(),
        caller_id: "assistant".into(),
        request_id: "dial".into(),
    };
    let input = TelephonyCallInput {
        contact: Some("Test".into()),
        phone_number: None,
        goal: "Test signaling".into(),
    };
    let cancel = CancellationToken::new();
    let failed_send = async { line.fixture.next_offer().await?.fail() };
    let (first, sent) = tokio::join!(dial.call(&scope, input.clone(), &cancel), failed_send);
    sent?;
    assert_eq!(first?.data.status, CallState::Unknown);
    let replay = timeout(Duration::from_secs(2), dial.call(&scope, input, &cancel)).await??;
    assert_eq!(replay.data.status, CallState::Unknown);
    let other = TelephonyScope {
        room_id: "other".into(),
        request_id: "check".into(),
        ..scope
    };
    let status = TelephonyGetCallStatusTool::new(line.clone());
    let query = TelephonyGetCallStatusInput {
        call_id: replay.data.call_id,
    };
    assert!(matches!(
        status.call(&other, query, &cancel).await,
        Err(ToolError::AccessRefused(_))
    ));
    assert_eq!(line.sent("offer")?, 1);
    line.fixture.shutdown().await
}
