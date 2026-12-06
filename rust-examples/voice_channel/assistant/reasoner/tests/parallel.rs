use super::*;
use tokio::sync::oneshot;

#[tokio::test(start_paused = true)]
async fn searches_can_finish_in_reverse_order_while_the_caller_keeps_talking()
-> Result<(), ChannelError> {
    tokio::time::timeout(Duration::from_secs(10), two_city_conversation()).await?
}

async fn two_city_conversation() -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let assistant = ChannelId::new("assistant")?;
    let worker = ChannelId::new("reasoner")?;
    let model = two_searches();
    kit.register_channel(AiChannel::new(
        assistant.clone(),
        model.clone(),
        AiChannelOptions::default(),
    )?)?;
    let research = MockAiProvider::new(MockAiProviderOptions {
        responses: vec!["Montreal: rain.".into(), "Paris: sun.".into()],
        ..Default::default()
    });
    kit.register_channel(AiChannel::new(
        worker.clone(),
        research,
        AiChannelOptions::default(),
    )?)?;
    context::install(&kit, &assistant)?;
    connect(&kit, assistant.clone(), &worker, true)?;
    let mut jobs = pending_searches(&kit, worker)?;
    let mut headset = Headset::attach(&kit, &assistant).await?;
    headset.say("How is the weather in Paris?").await?;
    let (paris, finish_paris) = jobs.recv().await.unwrap();
    assert_eq!(
        headset.spoken.recv().await.as_deref(),
        Some("Checking Paris.")
    );
    headset.say("Check Montreal too.").await?;
    let (montreal, finish_montreal) = jobs.recv().await.unwrap();
    assert_ne!(paris.room_id, montreal.room_id);
    assert!(
        matches!(paris.content, roomkit::model::EventContent::Text(t) if t.body.contains("<task>\nHow is the weather in Paris?\n</task>"))
    );
    assert!(
        matches!(montreal.content, roomkit::model::EventContent::Text(t) if t.body.contains("<task>\nCheck Montreal too.\n</task>"))
    );
    assert_eq!(
        headset.spoken.recv().await.as_deref(),
        Some("Checking Montreal.")
    );

    headset.say("What is the capital of Japan?").await?;
    assert_eq!(headset.spoken.recv().await.as_deref(), Some("Tokyo."));
    finish_montreal.send(()).unwrap();
    assert_eq!(
        headset.spoken.recv().await.as_deref(),
        Some("Rain in Montreal.")
    );
    finish_paris.send(()).unwrap();
    assert_eq!(
        headset.spoken.recv().await.as_deref(),
        Some("Sun in Paris.")
    );
    headset.input.finish_input();
    headset.input.wait().await?;
    kit.close().await?;
    let calls = model.calls();
    let handbacks: Vec<_> = calls
        .iter()
        .filter_map(|call| call.messages.last())
        .map(|message| message.content.text())
        .filter(|text| text.contains("<worker_output>"))
        .collect();
    assert_eq!(handbacks.len(), 2);
    assert!(handbacks[0].contains("<worker_output>\nMontreal: rain.\n</worker_output>"));
    assert!(handbacks[1].contains("<worker_output>\nParis: sun.\n</worker_output>"));
    Ok(())
}

fn two_searches() -> MockAiProvider {
    MockAiProvider::new(MockAiProviderOptions {
        ai_responses: Some(vec![
            delegation("first", "Check Paris."),
            AiResponse::new("Checking Paris."),
            delegation("second", "Check Paris."),
            AiResponse::new("Checking Montreal."),
            AiResponse::new("Tokyo."),
            AiResponse::new("Rain in Montreal."),
            AiResponse::new("Sun in Paris."),
        ]),
        streaming: true,
        ..Default::default()
    })
}

fn pending_searches(
    kit: &RoomKit,
    worker: ChannelId,
) -> Result<mpsc::UnboundedReceiver<(RoomEvent, oneshot::Sender<()>)>, ChannelError> {
    let (started, jobs) = mpsc::unbounded_channel();
    kit.hook(
        HookTrigger::BeforeAiGeneration,
        move |event: AiGenerationEvent, _: RoomContext| {
            let (release, wait) = oneshot::channel();
            let trigger = event.trigger.unwrap();
            started.send((trigger, release)).unwrap();
            async move {
                wait.await.unwrap();
                HookResult::allow(AllowOptions::default())
            }
        },
        HookOptions {
            channel_ids: Some([worker].into()),
            ..Default::default()
        },
    )?;

    Ok(jobs)
}
