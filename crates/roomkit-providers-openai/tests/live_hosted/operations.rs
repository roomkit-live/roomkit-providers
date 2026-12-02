use super::{options, server::*, session};
use roomkit_realtime::{
    InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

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
