use super::*;
use crate::Command;
use whatsapp_rust::prelude::Jid;
use whatsapp_rust::test_support::CallFixture;

type Result = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[test]
fn pairing_rejects_text_before_opening_the_device_store() {
    let result = Session::open(
        Path::new(file!()),
        None,
        "test",
        Some(TextOptions::default()),
    );
    assert!(matches!(
        result,
        Err(Error::Invalid("Link WhatsApp before enabling text"))
    ));
}

#[test]
fn only_a_restored_device_can_receive_text_or_take_a_line_command() {
    let account = "12025550123";
    let restore = |text| Operation::Restore {
        account: account.into(),
        text,
    };
    for operation in [
        Operation::Pair,
        Operation::Unlink {
            account: account.into(),
            local_only: false,
        },
        Operation::Unlink {
            account: account.into(),
            local_only: true,
        },
    ] {
        let (session, worker) = operation.channels("test");
        assert!(worker.text.is_none() && session.text.is_none());
        assert!(session.queue(Command::LoadContacts).is_err());
    }

    let (session, worker) = restore(Some(TextOptions::default())).channels("test");
    assert!(worker.text.is_some() && session.text.is_some());
    assert!(session.queue(Command::LoadContacts).is_err());

    let (session, worker) = restore(None).channels("test");
    assert!(worker.text.is_none() && session.text.is_none());
    assert!(session.queue(Command::LoadContacts).is_ok());
    assert!(session.queue(Command::LoadContacts).is_err());
}

#[tokio::test]
async fn reset_released_sqlite_device_for_fresh_pairing() -> Result {
    use whatsapp_rust::store::commands::DeviceCommand;
    let store = SqliteStore::open("file:pairing_test?mode=memory&cache=shared").await?;
    let database = store.database();
    let id = store.device_id();
    let client = Bot::builder().with_backend(store).build().await?.client();
    let phone = Jid::pn("12025550123").with_device(1);
    client
        .persistence_manager()
        .process_command(DeviceCommand::SetId(Some(phone.clone())))
        .await;
    client.persistence_manager().flush().await?;
    release_client(client).await.unwrap();
    let stored = Bot::builder()
        .with_backend(database.store(id))
        .build()
        .await?
        .client();
    assert_eq!(stored.pn(), Some(phone));
    release_client(stored).await.unwrap();
    let reset = database.reset_device(id).await?;
    let fresh = Bot::builder().with_backend(reset).build().await?.client();
    assert!(fresh.pn().is_none());
    release_client(fresh).await.unwrap();
    Ok(())
}

#[tokio::test]
async fn refused_unlink_is_not_a_successful_shutdown() -> Result {
    // The fixture refuses unsupported IQ requests with a synthetic 503.
    let fixture = CallFixture::new().await?;
    let identity = fixture.client().pn().unwrap();
    assert!(deregister(fixture.client()).await.is_err());
    let requests = fixture.outgoing_stanzas()?;
    let mut removals = requests.iter().filter_map(|node| {
        node.as_node_ref()
            .get_optional_child("remove-companion-device")
            .and_then(|child| child.attrs().optional_jid("jid"))
    });
    assert_eq!(removals.next(), Some(identity));
    assert!(removals.next().is_none());
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn unlink_checks_identity_before_reset_and_never_pairs() -> Result {
    use whatsapp_rust::store::commands::DeviceCommand;
    let path = "file:unlink_test?mode=memory&cache=shared";
    let store = SqliteStore::open(path).await?;
    let database = store.database();
    let id = store.device_id();
    let client = Bot::builder().with_backend(store).build().await?.client();
    let phone = Jid::pn("12025550123").with_device(1);
    client
        .persistence_manager()
        .process_command(DeviceCommand::SetId(Some(phone.clone())))
        .await;
    client.persistence_manager().flush().await?;
    release_client(client).await.unwrap();

    for local_only in [false, true] {
        let (_session, worker) = Session::channels(false, CancellationToken::new());
        assert!(
            worker
                .unlink(path, "12025550124", local_only)
                .await
                .is_err()
        );
    }
    let stored = Bot::builder()
        .with_backend(database.store(id))
        .build()
        .await?
        .client();
    assert_eq!(stored.pn(), Some(phone));
    release_client(stored).await.unwrap();
    let (_session, worker) = Session::channels(false, CancellationToken::new());
    worker.unlink(path, "12025550123", true).await.unwrap();
    let fresh = Bot::builder()
        .with_backend(database.store(id))
        .build()
        .await?
        .client();
    assert!(fresh.pn().is_none());
    release_client(fresh).await.unwrap();
    Ok(())
}
