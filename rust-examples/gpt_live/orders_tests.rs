use crate::{call, mock};
use crate::{
    order_conversation,
    orders::{self, TOOL},
};
use futures_util::StreamExt;
use roomkit::model::ParticipantId;
use roomkit::{ChannelError, model::Metadata};
use roomkit_ai::ToolResult;
use roomkit_realtime::RealtimeVoiceChannelOptions;
use roomkit_realtime::{MockRealtimeTransport, StartSessionOptions};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async};

type Socket = WebSocketStream<TcpStream>;

async fn receive(socket: &mut Socket, kind: &str) -> Value {
    let frame = socket.next().await.unwrap().unwrap();
    let event: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(event["type"], kind);
    event
}

fn check_declarations(session: &Value) {
    let instructions = session["instructions"].as_str().unwrap();
    assert!(instructions.contains("## Skill: order-status"));
    assert!(instructions.contains("ask for its four-digit number"));
    let tools = session
        .pointer("/delegation/responses/tools")
        .unwrap()
        .as_array()
        .unwrap();
    let tool = tools.iter().find(|tool| tool["name"] == TOOL).unwrap();
    assert_eq!(tool["type"], "function");
    assert_eq!(tool["parameters"]["required"], json!(["order_number"]));
}

// The peer scripts the model's two spoken replies with identifiable PCM. It only
// sends the second after the real handler returns the status for the supplied number.
async fn scripted_peer(listener: TcpListener) -> Result<(), ChannelError> {
    let mut socket = accept_async(listener.accept().await?.0).await?;
    check_declarations(&receive(&mut socket, "session.start").await["session"]);
    mock::send(
        &mut socket,
        json!({"type":"session.started","session":{"id":"order-demo"}}),
    )
    .await?;
    receive(&mut socket, "session.input_audio.append").await;
    mock::send(
        &mut socket,
        json!({"type":"session.output_audio.delta","delta":"AQABAA=="}),
    )
    .await?;
    receive(&mut socket, "session.input_audio.append").await;
    lookup_exchange(&mut socket).await?;
    mock::send(
        &mut socket,
        json!({"type":"session.output_audio.delta","delta":"AgACAA=="}),
    )
    .await?;
    receive(&mut socket, "session.close").await;
    mock::send(&mut socket, json!({"type":"session.closed"})).await
}

async fn lookup_exchange(socket: &mut Socket) -> Result<(), ChannelError> {
    let response =
        |event: Value| json!({"type":"response.event","delegation_id":"lookup","event":event});
    mock::send(socket, response(json!({"type":"response.created"}))).await?;
    mock::send(
        socket,
        response(json!({"type":"response.output_item.done","item":{
            "type":"function_call", "call_id":"order-call","name":"get_order_status",
            "arguments":r#"{"order_number":"0073"}"#,"status":"completed"
        }})),
    )
    .await?;
    let output = receive(socket, "response.item.create").await;
    let item = &output["item"];
    assert_eq!(item["type"], "function_call_output");
    assert_eq!(item["call_id"], "order-call");
    let result: Value = serde_json::from_str(item["output"].as_str().unwrap())?;
    assert_eq!(result, json!({"order_number":"0073","status":"processing"}));
    mock::send(
        socket,
        response(json!({"type":"response.completed","response":{}})),
    )
    .await?;
    receive(socket, "response.create").await;
    Ok(())
}

#[tokio::test]
async fn the_headset_skill_and_tool_complete_a_lookup_on_one_hosted_session() {
    let (listener, config) = mock::endpoint().await.unwrap();
    let caller = async {
        let transport = Arc::new(MockRealtimeTransport::default());
        let options = RealtimeVoiceChannelOptions {
            input_sample_rate: 24_000,
            output_sample_rate: 24_000,
            ..Default::default()
        };
        let options = order_conversation::with_orders(options)?;
        let (kit, channel, room) = call::room(
            call::ProviderConfig::OpenAI(Box::new(config)),
            Arc::<MockRealtimeTransport>::clone(&transport),
            options,
        )
        .await?;
        let session = channel
            .start_session(
                room,
                ParticipantId::new("caller")?,
                Arc::new(()),
                StartSessionOptions::default(),
            )
            .await?;
        for (turn, sample) in [1_i16, 2].into_iter().enumerate() {
            transport
                .simulate_client_audio(&session, sample.to_le_bytes().repeat(480).into())
                .await?;
            while transport.sent_audio().len() <= turn {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let audio = transport.sent_audio();
            let (id, bytes) = audio.last().unwrap();
            assert_eq!(id, &session.id);
            assert_eq!(bytes.as_ref(), sample.to_le_bytes().repeat(2));
        }
        channel.end_session(&session).await;
        channel.close().await;
        kit.close().await?;
        Ok::<(), ChannelError>(())
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(scripted_peer(listener), Box::pin(caller))
    })
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn demo_orders_distinguish_shipped_unknown_and_invalid_numbers() {
    let args = |number: &str| Metadata::from_iter([("order_number".into(), json!(number))]);
    for (number, status) in [("1042", "shipped"), ("9999", "not_found")] {
        let result = orders::handle(TOOL.into(), args(number)).await.unwrap();
        assert_eq!(
            result,
            ToolResult::Json(json!({"order_number":number,"status":status}))
        );
    }
    for invalid in [
        Metadata::new(),
        args("73"),
        args("10AB"),
        Metadata::from_iter([("order_number".into(), json!(73))]),
    ] {
        assert!(orders::handle(TOOL.into(), invalid).await.is_err());
    }
}
