use super::*;
use tokio::time::timeout;
use whatsapp_rust::test_support::CallFixture;

type Result = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[test]
fn resolve_only_unambiguous_registered_recipient() {
    use whatsapp_rust::{
        NodeBuilder,
        wacore::iq::{
            spec::IqSpec,
            usync::{IsOnWhatsAppQueryType, IsOnWhatsAppSpec, IsOnWhatsAppUser},
        },
    };
    let phone = Jid::pn("12025550123");
    let lid = Jid::lid("333333333333333");
    let query = IsOnWhatsAppSpec::new(
        vec![IsOnWhatsAppUser {
            jid: phone.clone(),
            known_lid: None,
        }],
        "lookup",
        IsOnWhatsAppQueryType::Pn,
    );
    let user = NodeBuilder::new("user")
        .attr("jid", phone.clone())
        .children([
            NodeBuilder::new("contact").attr("type", "in").build(),
            NodeBuilder::new("lid").attr("val", lid.clone()).build(),
        ])
        .build();
    let list = NodeBuilder::new("list").children([user]).build();
    let response = NodeBuilder::new("iq")
        .attr("type", "result")
        .children([NodeBuilder::new("usync").children([list]).build()])
        .build();
    let mut rows = query.parse_response(&response.as_node_ref()).unwrap();
    assert_eq!(approved_peer(&phone, &rows), Ok(lid));
    assert!(approved_peer(&Jid::pn("12025550124"), &rows).is_err());
    assert!(approved_peer(&phone, &[rows[0].clone(), rows[0].clone()]).is_err());
    rows[0].is_registered = false;
    assert_eq!(approved_peer(&phone, &rows), Err("recipient_unavailable"));
}

#[tokio::test]
async fn missing_mapping_looks_up_only_the_approved_number_before_an_offer() -> Result {
    let fixture = CallFixture::new().await?;
    let (status, rx) = watch::channel(Status::Connecting);
    let (_write, mic) = async_channel::bounded(1);
    let (speaker, _read) = async_channel::bounded(8);
    // This server rejects all lookup IQs. It must never receive an offer.
    let result = timeout(
        Duration::from_secs(5),
        call(
            Arc::clone(fixture.client()),
            Target::Dial(Jid::pn("12025550123")),
            mic,
            speaker,
            None,
            &status,
            &CancellationToken::new(),
        ),
    )
    .await?;
    assert!(result.is_err());
    assert!(matches!(*rx.borrow(), Status::Failed("lookup_failed")));
    let sent = fixture.outgoing_stanzas()?;
    let mut queries = 0;
    for node in &sent {
        let node = node.as_node_ref();
        let Some(sync) = node.get_optional_child("usync") else {
            continue;
        };
        if sync
            .get_optional_child("query")
            .and_then(|q| q.get_optional_child("contact"))
            .is_none()
        {
            continue;
        }
        queries += 1;
        let users = sync.get_optional_child("list").unwrap().children().unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(
            users[0]
                .get_optional_child("contact")
                .unwrap()
                .content_bytes(),
            Some("+12025550123".as_bytes())
        );
    }
    assert_eq!(queries, 1);
    assert!(
        !sent
            .iter()
            .any(|node| node.as_node_ref().get_optional_child("offer").is_some())
    );
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn outgoing_offer_is_not_pickup_and_cancellation_terminates() -> Result {
    let fixture = CallFixture::new().await?;
    let peer = fixture.cache_peer_phone("12025550123").await;
    let (status, mut rx) = watch::channel(Status::Connecting);
    let stop = CancellationToken::new();
    let (_write, mic) = async_channel::bounded(1);
    let (speaker, _read) = async_channel::bounded(8);
    let sent = |action: &str| {
        fixture
            .outgoing_stanzas()
            .unwrap()
            .iter()
            .any(|n| n.as_node_ref().get_optional_child(action).is_some())
    };
    let cancel = async {
        fixture.next_offer().await.unwrap().complete().unwrap();
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow().name(), "dialing");
        stop.cancel();
    };
    timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(
            call(
                Arc::clone(fixture.client()),
                Target::Dial(peer),
                mic,
                speaker,
                None,
                &status,
                &stop
            ),
            cancel
        );
        result.unwrap();
    })
    .await?;
    assert_eq!(rx.borrow().name(), "ended");
    assert!(matches!(*rx.borrow(), Status::Ended("sent")));
    assert!(sent("terminate"));
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn cancelled_pending_send_never_retries() -> Result {
    let fixture = CallFixture::new().await?;
    let peer = fixture.cache_peer_phone("12025550123").await;
    let (status, _) = watch::channel(Status::Connecting);
    let stop = CancellationToken::new();
    let (write, mic) = async_channel::bounded(1);
    let (speaker, _read) = async_channel::bounded(8);
    let interrupt = async {
        let offer = fixture.next_offer().await.unwrap();
        stop.cancel();
        offer
    };
    let (result, offer) = tokio::join!(
        call(
            Arc::clone(fixture.client()),
            Target::Dial(peer),
            mic,
            speaker,
            None,
            &status,
            &stop
        ),
        interrupt
    );
    result.unwrap();
    // A pending write can still reach the peer. The SDK unregisters
    // the call and closes our media endpoints without retrying it.
    assert!(write.is_closed());
    drop(offer.complete());
    assert_eq!(
        fixture
            .outgoing_stanzas()?
            .iter()
            .filter(|n| n.as_node_ref().get_optional_child("offer").is_some())
            .count(),
        1
    );
    fixture.shutdown().await?;
    Ok(())
}
