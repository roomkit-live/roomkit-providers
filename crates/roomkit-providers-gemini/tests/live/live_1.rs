//! Gemini Live 1 on the `BidiGenerateContent` socket.
use super::*;

#[tokio::test]
async fn history_and_injections_keep_assistant_text_in_user_turns() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup_for("models/gemini-live-1")),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Client(json!({"clientContent":{"turns":[
            {"role":"user","parts":[{"text":"Ma commande ?"}]},
            {"role":"user","parts":[{"text":"[Assistant previously said] Elle est en route."}]}
        ],"turnComplete":false}})),
        Frame::Client(json!({"clientContent":{"turns":[
            {"role":"user","parts":[{"text":"[Assistant previously said] Livraison mardi."}]}
        ],"turnComplete":false}})),
        Frame::Client(
            json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}}),
        ),
        Frame::Client(json!({"clientContent":{"turns":[
            {"role":"user","parts":[{"text":"[Assistant previously said] Avant midi."}]}
        ],"turnComplete":false}})),
        Frame::Client(json!({"clientContent":{"turns":[
            {"role":"user","parts":[{"text":"Et demain ?"}]}
        ],"turnComplete":true}})),
        Frame::ClientClose(None),
    ])
    .await;
    let p = provider_for(peer.url(), "gemini-live-1");
    let s = session();
    let history = json!([
        {"role":"user","text":"Ma commande ?"},
        {"role":"assistant","text":"Elle est en route."}
    ]);
    let options = ConnectOptions {
        provider_config: Some([("history".into(), history)].into_iter().collect()),
        ..Default::default()
    };
    p.connect(Arc::clone(&s), &options).await.unwrap();
    let mut silent = InjectTextOptions {
        role: "assistant".into(),
        silent: true,
    };
    p.inject_text(&s, "Livraison mardi.", &silent)
        .await
        .unwrap();
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    silent.role = "model".into();
    p.inject_text(&s, "Avant midi.", &silent).await.unwrap();
    p.inject_text(&s, "Et demain ?", &InjectTextOptions::default())
        .await
        .unwrap();
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}

#[tokio::test]
async fn cache_tokens_are_part_of_the_prompt_and_usage_is_per_report() {
    let peer = WebSocketPeer::serving(vec![
        Frame::Client(setup_for("models/gemini-live-1")),
        Frame::Server(json!({"setupComplete":{}})),
        Frame::Server(json!({"usageMetadata":{
            "promptTokenCount":100,"cachedContentTokenCount":60,
            "responseTokenCount":12,"thoughtsTokenCount":4,"totalTokenCount":118,
            "toolUsePromptTokenCount":2,"toolUsePromptTokensDetails":[{"modality":"TEXT","tokenCount":2}],
            "promptTokensDetails":[{"modality":"TEXT","tokenCount":80},{"modality":"AUDIO","tokenCount":20}],
            "cacheTokensDetails":[{"modality":"TEXT","tokenCount":50},{"modality":"TEXT","tokenCount":10}],
            "responseTokensDetails":[{"modality":"AUDIO","tokenCount":12}]
        }})),
        Frame::Client(json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQA="}}})),
        Frame::Server(json!({"usageMetadata":{"responseTokenCount":3}})),
        Frame::ClientClose(None),
    ]).await;
    let p = provider_for(peer.url(), "models/gemini-live-1");
    let (tx, mut reports) = mpsc::unbounded_channel();
    p.on_usage(Arc::new(move |_, usage| {
        tx.send(usage).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    let usage = recv(&mut reports).await;
    assert_eq!(s.last_usage(), usage);
    assert_eq!(
        json!(usage),
        json!({
            "input_tokens":100,"output_tokens":16,"cached_content_token_count":60,
            "thoughts_token_count":4,"total_token_count":118,"prompt_tokens_details":{"TEXT":80,"AUDIO":20},
            "tool_use_prompt_token_count":2,"tool_use_prompt_tokens_details":{"TEXT":2},
            "cache_tokens_details":{"TEXT":60},"response_tokens_details":{"AUDIO":12}
        })
    );
    p.send_audio(&s, Bytes::from_static(&[1, 0])).await.unwrap();
    let next = recv(&mut reports).await;
    assert_eq!(s.last_usage(), next);
    assert_eq!(json!(next), json!({"input_tokens":0,"output_tokens":3}));
    p.disconnect(&s).await.unwrap();
    peer.finish().await.unwrap();
}
