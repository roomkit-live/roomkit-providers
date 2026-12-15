//! Keep the signaling connection alive for the reply to our termination.
//! The SDK owns target selection, generation checks and the single send.
use std::time::Duration;

use tokio::time::timeout;
use whatsapp_rust::{
    NodeFilter, OwnedNodeRef,
    prelude::Client,
    voip::{CallHandle, CallTermination},
};

const ACK_WAIT: Duration = Duration::from_secs(2);

// This is the SDK send outcome, not an acknowledgment from the handset.
// Even a local-only termination tears down media. Never retry a stale handle.
fn hangup_status(outcome: &CallTermination) -> &'static str {
    match outcome {
        CallTermination::PeerNotified => "sent",
        CallTermination::PartlyNotified { .. } => "partial",
        CallTermination::LocalOnly(_) => "local_only",
        CallTermination::AlreadyEnded => "already_ended",
        _ => "unknown",
    }
}

fn acknowledgement(node: &OwnedNodeRef, id: &str) -> Option<&'static str> {
    let mut attrs = node.attrs();
    if attrs.optional_string("id").as_deref() != Some(id)
        || attrs.optional_string("class").as_deref() != Some("call")
    {
        return None;
    }
    let kind = attrs.optional_string("type");
    if node.get_attr("error").is_some()
        || node.get_attr("code").is_some()
        || node.get_optional_child("error").is_some()
        || kind.as_deref() == Some("error")
    {
        return Some("ack_error");
    }
    // Some clients use an untyped call ack. The wrapper id must match either way.
    matches!(kind.as_deref(), None | Some("terminate")).then_some("acknowledged")
}

pub(super) async fn terminate(
    client: &Client,
    handle: &CallHandle,
    connected: bool,
) -> &'static str {
    // A ringing call can fan out to several devices. One ACK cannot confirm all
    // of them. Only a connected direct call has a single answering device.
    let observers = connected.then(|| {
        let sent = client
            .wait_for_sent_node(NodeFilter::tag("call").attr("to", handle.peer_jid().to_string()));
        // Register before the send: the response may race the local write completion.
        let early = client.wait_for_node(NodeFilter::tag("ack").attr("class", "call"));
        (sent, early)
    });
    let result = match timeout(Duration::from_secs(5), handle.terminate()).await {
        Ok(outcome) => hangup_status(&outcome),
        Err(_) => return "timeout",
    };
    let Some((mut sent, mut early)) = observers else {
        return result;
    };
    if result != "sent" {
        return result;
    }
    // wait_for_sent_node is resolved by the SDK before it writes to the socket.
    let Ok(Some(stanza)) = sent.try_recv() else {
        return "unverified_target";
    };
    let node = stanza.as_node_ref();
    let Some(action) = node.get_optional_child("terminate") else {
        return "unverified_target";
    };
    if action.attrs().optional_string("call-id").as_deref() != Some(handle.call_id()) {
        return "unverified_target";
    }
    let Some(id) = node
        .attrs()
        .optional_string("id")
        .map(std::borrow::Cow::into_owned)
    else {
        return "unverified_target";
    };
    // Subscribe by id before inspecting the first buffered ACK so that a late
    // response to a different action cannot consume the hangup's waiter.
    let exact = client.wait_for_node(NodeFilter::tag("ack").attr("class", "call").attr("id", &id));
    if let Ok(Some(ack)) = early.try_recv()
        && let Some(status) = acknowledgement(&ack, &id)
    {
        return status;
    }
    match timeout(ACK_WAIT, exact).await {
        Ok(Ok(ack)) => acknowledgement(&ack, &id).unwrap_or("ack_unverified"),
        Ok(Err(_)) => "ack_unverified",
        Err(_) => "ack_timeout",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::{CallError, NodeBuilder, async_channel, test_support::CallFixture};
    type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

    async fn answered_call(fixture: &CallFixture, device: u16) -> Result<CallHandle> {
        let client = fixture.client();
        let (_mic_tx, mic) = async_channel::bounded(1);
        let (speaker, _rx) = async_channel::bounded(8);
        let voip = client.voip();
        let start = voip.call(fixture.peer()).audio_opus(mic, speaker).start();
        let (result, ()) = tokio::join!(start, async {
            fixture.next_offer().await.unwrap().complete().unwrap();
        });
        let handle = result?;
        let winner = fixture.peer().with_device(device);
        let accept = NodeBuilder::new("accept")
            .attr("call-id", handle.call_id())
            .attr("call-creator", client.lid().unwrap())
            .children([NodeBuilder::new("audio")
                .attr("enc", "opus")
                .attr("rate", "16000")
                .build()])
            .build();
        fixture
            .inject(
                NodeBuilder::new("call")
                    .attr("from", winner.clone())
                    .attr("id", "pick-up")
                    .attr("t", "1788840000")
                    .children([accept])
                    .build(),
            )
            .await?;
        assert_eq!(handle.peer_jid(), winner);
        Ok(handle)
    }

    #[tokio::test]
    async fn hangup_waits_for_matching_ack_from_signaling() -> Result {
        for (device, kind, expected) in [
            (0, Some("terminate"), "acknowledged"),
            (2, None, "acknowledged"),
            (2, Some("offer"), "ack_unverified"),
            (0, Some("error"), "ack_error"),
        ] {
            let fixture = CallFixture::new().await?;
            let client = fixture.client();
            let handle = answered_call(&fixture, device).await?;
            let observe = client.wait_for_sent_node(NodeFilter::tag("call"));
            let end = terminate(client, &handle, true);
            tokio::pin!(end);
            let stanza = tokio::select! {
                biased;
                result = &mut end => panic!("ended before acknowledgment: {result}"),
                sent = observe => sent?,
            };
            let node = stanza.as_node_ref();
            assert_eq!(node.attrs().jid("to"), fixture.peer().with_device(device));
            let action = node.get_optional_child("terminate").unwrap();
            assert_eq!(
                action.attrs().optional_string("call-id").as_deref(),
                Some(handle.call_id())
            );
            let id = node.attrs().optional_string("id").unwrap().into_owned();
            let ack = |id: &str| NodeBuilder::new("ack").attr("class", "call").attr("id", id);
            // A delayed reply to another action on this same call must not count.
            fixture
                .inject(ack(handle.call_id()).attr("type", "terminate").build())
                .await?;
            assert!(timeout(Duration::from_millis(20), &mut end).await.is_err());
            let response = match kind {
                Some("error") => ack(&id).attr("error", "403"),
                Some(action) => ack(&id).attr("type", action),
                None => ack(&id),
            };
            fixture.inject(response.build()).await?;
            assert_eq!(end.await, expected);
            // The sibling dismissal at pickup has a reason of accepted_elsewhere.
            assert_eq!(
                fixture
                    .outgoing_stanzas()?
                    .iter()
                    .filter(|n| {
                        n.as_node_ref()
                            .get_optional_child("terminate")
                            .is_some_and(|node| node.get_attr("reason").is_none())
                    })
                    .count(),
                1
            );
            fixture.shutdown().await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn connected_hangup_without_reply_is_unconfirmed() -> Result {
        let fixture = CallFixture::new().await?;
        let handle = answered_call(&fixture, 2).await?;
        assert_eq!(
            terminate(fixture.client(), &handle, true).await,
            "ack_timeout"
        );
        fixture.shutdown().await?;
        Ok(())
    }

    #[test]
    fn hangup_distinguishes_local_teardown_from_notification() {
        assert_eq!(
            hangup_status(&CallTermination::AlreadyEnded),
            "already_ended"
        );
        assert_eq!(
            hangup_status(&CallTermination::LocalOnly(CallError::ResponseTimeout)),
            "local_only"
        );
        assert_eq!(
            hangup_status(&CallTermination::PartlyNotified {
                notified: 1,
                unconfirmed: 1
            }),
            "partial"
        );
    }
}
