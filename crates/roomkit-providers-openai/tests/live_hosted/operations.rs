use super::{OpenAILiveProvider, OpenAiLiveConfig, options, server::*, session};
use roomkit_providers_openai::live::{HostedReasoning, LiveDelegationPolicy};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn live_12_eagerness_restarts_only_for_a_valid_change() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let mut backend = HostedReasoning::new("gpt-6.3-astra");
    backend
        .extra
        .insert("include_input_audio".into(), json!(true));
    let mut config = OpenAiLiveConfig::hosted("offline", backend);
    config.model = "gpt-live-1.2".into();
    config.base_url = format!("ws://{}", listener.local_addr().unwrap());
    let provider = OpenAILiveProvider::new(config).unwrap();
    let server = tokio::spawn(async move {
        for level in ["low", "high"] {
            let (mut socket, start) = accept(&listener).await;
            let session = &start["session"];
            assert_eq!(session["model"], "gpt-live-1.2");
            assert_eq!(session["speech_eagerness"], level);
            assert_eq!(session["audio"]["output"]["voice"], "senda");
            assert_eq!(
                session["delegation"]["responses"]["include_input_audio"],
                true
            );
            started(&mut socket, level).await;
            close(&mut socket).await;
        }
    });
    let session = session();
    let settings = |level| Some(serde_json::from_value(json!({"speech_eagerness":level})).unwrap());
    let start = ConnectOptions {
        voice: Some("senda".into()),
        provider_config: settings("low"),
        ..options()
    };
    provider
        .connect(Arc::clone(&session), &start)
        .await
        .unwrap();
    for level in ["low", "invalid", "high"] {
        let update = ReconfigureOptions {
            provider_config: settings(level),
            ..Default::default()
        };
        let result = provider.reconfigure(Arc::clone(&session), &update).await;
        if level == "invalid" {
            assert!(result.unwrap_err().to_string().contains("speech_eagerness"));
        } else {
            result.unwrap();
        }
    }
    provider.close().await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn appends_and_tool_updates_keep_the_connection_and_voice_changes_reseed_it() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_secs(1)).await;
    let server = tokio::spawn(expect_reconfigure(listener));

    let session = session();
    provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap();
    let empty = provider
        .inject_text(&session, "\u{001c} ", &InjectTextOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(empty.status, InjectionStatus::NotSent);
    assert!(!empty.retryable);
    provider.interrupt(&session).await.unwrap();
    provider
        .submit_tool_result(&session, "unknown", "ignored")
        .await
        .unwrap();
    for (role, silent, text) in [
        ("system", false, "Be formal."),
        ("user", true, "a silent fact"),
        ("user", false, "a spoken fact"),
        ("assistant", false, "Hello"),
        // A reported event is information (RFC §12.4.1): relayed in the
        // model's words, or thought over when silent, never an instruction.
        ("event", false, "a reported event"),
        ("event", true, "a silent reported event"),
    ] {
        let r = provider
            .inject_text(
                &session,
                text,
                &InjectTextOptions {
                    role: role.into(),
                    silent,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.status, InjectionStatus::Sent);
    }
    let update = ReconfigureOptions {
        system_prompt: Some("word ".repeat(451)),
        tools: Some(vec![json!({"name":"changed"})]),
        ..Default::default()
    };
    provider
        .reconfigure(Arc::clone(&session), &update)
        .await
        .unwrap();
    provider
        .reconfigure(Arc::clone(&session), &update)
        .await
        .unwrap();
    provider
        .reconfigure(
            Arc::clone(&session),
            &ReconfigureOptions {
                voice: Some("cedar".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        session.provider_session_id.lock().unwrap().as_deref(),
        Some("new")
    );
    provider.close().await.unwrap();
    server.await.unwrap();
}

async fn expect_reconfigure(listener: tokio::net::TcpListener) {
    let (mut socket, start) = accept(&listener).await;
    started(&mut socket, "old").await;
    for (kind, content) in [
        ("session.instructions.append", "Be formal."),
        ("session.thinking.append", "a silent fact"),
        ("session.commentary.append", "a spoken fact"),
        (
            "session.instructions.append",
            "Say this to the user now, as your next words, then listen: “Hello”",
        ),
        ("session.commentary.append", "a reported event"),
        ("session.thinking.append", "a silent reported event"),
    ] {
        assert_eq!(
            read(&mut socket).await,
            json!({"type":kind,"delegation_id":null,"content":content})
        );
    }
    // Python uses plain token chunks for a new prompt, with a null delegation ID.
    for content in ["word ".repeat(449), "word word".into()] {
        assert_eq!(
            read(&mut socket).await,
            json!({"type":"session.instructions.append","delegation_id":null,"content":content})
        );
    }
    let update = read(&mut socket).await;
    assert_eq!(update["type"], "session.update");
    let tools = update
        .pointer("/session/delegation/responses/tools")
        .unwrap()
        .clone();
    assert_eq!(tools[0]["name"], "changed");
    close(&mut socket).await;
    let (mut new, restart) = accept(&listener).await;
    let updated = restart.get("session").unwrap();
    assert_eq!(updated["instructions"], "word ".repeat(451));
    assert_eq!(updated["audio"]["output"]["voice"], "cedar");
    assert_eq!(
        updated["audio"]["format"],
        start["session"]["audio"]["format"]
    );
    assert_eq!(
        updated.pointer("/delegation/responses/tools").unwrap(),
        &tools
    );
    started(&mut new, "new").await;
    close(&mut new).await;
}

#[tokio::test]
async fn the_delegation_policy_follows_the_prompt_and_the_tools() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let policy = LiveDelegationPolicy {
        guidance: Some("Be patient.".into()),
        ..Default::default()
    };
    let mut config = OpenAiLiveConfig::integrator("offline");
    config.base_url = format!("ws://{}", listener.local_addr().unwrap());
    config.delegation_policy = Some(policy.clone());
    let provider = OpenAILiveProvider::new(config).unwrap();
    let first = options().tools.unwrap();
    let second = vec![json!({"name":"changed","description":"Another tool."})];
    let expected = [policy.render(&second), {
        let policy = policy.render(&second);
        format!("New prompt.\n\n{policy}")
    }];
    let prompt = options().system_prompt.unwrap();
    let start = format!("{prompt}\n\n{}", policy.render(&first));
    let server = tokio::spawn(async move {
        let (mut socket, message) = accept(&listener).await;
        assert_eq!(message["session"]["instructions"], start);
        started(&mut socket, "id").await;
        for text in expected {
            let mut received = String::new();
            while received.len() < text.len() {
                let append = read(&mut socket).await;
                assert_eq!(append["type"], "session.instructions.append");
                received.push_str(append["content"].as_str().unwrap());
            }
            assert_eq!(received, text);
        }
        close(&mut socket).await;
    });
    let session = session();
    provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap();
    for update in [
        ReconfigureOptions {
            tools: Some(first),
            ..Default::default()
        },
        ReconfigureOptions {
            tools: Some(second),
            ..Default::default()
        },
        ReconfigureOptions {
            system_prompt: Some("New prompt.".into()),
            ..Default::default()
        },
    ] {
        provider
            .reconfigure(Arc::clone(&session), &update)
            .await
            .unwrap();
    }
    provider.close().await.unwrap();
    server.await.unwrap();
}
