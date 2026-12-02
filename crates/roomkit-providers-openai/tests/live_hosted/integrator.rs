use super::server;
use super::*;
use roomkit_realtime::{
    MockRealtimeTransport, RealtimeVoiceChannel, RealtimeVoiceChannelOptions, ReasoningBackend,
    ReasoningOutput, ReasoningRequest, ReasoningStream, ReconfigureOptions, StartSessionOptions,
};

fn integrator(url: &str) -> OpenAILiveProvider {
    let mut config = OpenAiLiveConfig::integrator("offline");
    url.clone_into(&mut config.base_url);
    OpenAILiveProvider::new(config).unwrap()
}

#[tokio::test]
async fn replays_the_python_integrator_conversation() {
    let case = case("integrator_delegation");
    let peer = WebSocketPeer::serving(case.frames).await;
    let provider = integrator(&peer.url());
    assert!(provider.supports_integrator_delegation());
    let session = session();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider.on_delegation(Arc::new(move |_, id, target| {
        tx.send((id, target)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    timeout(Duration::from_secs(5), async {
        provider
            .connect(Arc::clone(&session), &options())
            .await
            .unwrap();
        provider
            .send_audio(&session, vec![0, 0, 16, 0].into())
            .await
            .unwrap();
        let (id, target) = rx.recv().await.unwrap();
        assert_eq!(target, roomkit_realtime::DelegationTarget::Integrator);
        provider
            .submit_delegation_output(&session, &id, "The value is seven.", true)
            .await
            .unwrap();
        provider.disconnect(&session).await.unwrap();
        peer.finish().await.unwrap();
    })
    .await
    .unwrap();
}

struct Backend;
impl ReasoningBackend for Backend {
    fn run(&self, request: ReasoningRequest) -> ReasoningStream<'_> {
        assert_eq!(request.delegation_id, "lookup-1");
        assert_eq!(request.transcript[0].text, "What is the gate?");
        assert_eq!(request.tools[0]["name"], "gate_lookup");
        Box::pin(futures_util::stream::iter([
            Ok(ReasoningOutput {
                spoken: false,
                ..ReasoningOutput::new("🌬".repeat(350))
            }),
            Ok(ReasoningOutput {
                is_final: true,
                ..ReasoningOutput::new("Gate C14.")
            }),
        ]))
    }
}

#[tokio::test]
async fn a_channel_backend_answers_one_openai_delegation_with_two_outputs() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let provider = Arc::new(integrator(&format!(
        "ws://{}",
        listener.local_addr().unwrap()
    )));
    let channel = RealtimeVoiceChannel::new(
        roomkit::model::ChannelId::new("voice").unwrap(),
        Arc::<OpenAILiveProvider>::clone(&provider),
        Arc::new(MockRealtimeTransport::default()),
        RealtimeVoiceChannelOptions {
            reasoning_backend: Some(Arc::new(Backend)),
            tools: options().tools,
            ..RealtimeVoiceChannelOptions::default()
        },
    )
    .unwrap();
    let (complete, outputs) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(answer_delegation(listener, complete));
    timeout(Duration::from_secs(8), async {
        let session = channel
            .start_session(
                roomkit::model::RoomId::new("room").unwrap(),
                roomkit::model::ParticipantId::new("p").unwrap(),
                Arc::new(()),
                StartSessionOptions::default(),
            )
            .await
            .unwrap();
        // The integrator's tools stay local, including changes after the handshake.
        channel
            .reconfigure_session(
                &session,
                &ReconfigureOptions {
                    tools: Some(vec![json!({"name":"gate_lookup"})]),
                    ..ReconfigureOptions::default()
                },
            )
            .await
            .unwrap();
        provider
            .send_audio(&session, vec![0, 0, 16, 0].into())
            .await
            .unwrap();
        // Wait for real provider callbacks and channel outputs before closing the socket.
        outputs.await.unwrap();
        channel.close().await;
        server.await.unwrap();
    })
    .await
    .unwrap();
}

async fn answer_delegation(
    listener: tokio::net::TcpListener,
    complete: tokio::sync::oneshot::Sender<()>,
) {
    let (mut socket, start) = server::accept(&listener).await;
    assert_eq!(start["session"]["delegation"], json!({"type":"client"}));
    server::started(&mut socket, "client-mode").await;
    // Wait for a client frame so the channel has published its session.
    assert_eq!(
        server::read(&mut socket).await["type"],
        "session.input_audio.append"
    );
    server::send(
        &mut socket,
        json!({"type":"session.input_transcript.delta","delta":"What is the gate?"}),
    )
    .await;
    server::send(&mut socket,json!({"type":"session.delegation.created","delegation":{"id":"lookup-1","target":"client"}})).await;
    for (kind, text) in [
        ("session.thinking.append", "🌬".repeat(225)),
        ("session.thinking.append", "🌬".repeat(125)),
        ("session.commentary.append", String::from("Gate C14.")),
    ] {
        assert_eq!(
            server::read(&mut socket).await,
            json!({"type":kind,"content":text,"delegation_id":"lookup-1"})
        );
    }
    complete.send(()).unwrap();
    server::close(&mut socket).await;
}
