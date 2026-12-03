pub(crate) use roomkit_providers_client::realtime::{Callbacks, Event, IN_CALLBACK};
use std::sync::Arc;
use tokio::sync::mpsc;

pub(super) async fn run(
    callbacks: &Callbacks,
    connection: Arc<super::connection::Connection>,
    mut events: mpsc::Receiver<Event>,
) {
    IN_CALLBACK
        .scope((), async {
            while let Some(event) = events.recv().await {
                if let Event::Ended(cause) = event {
                    if connection.end_once()
                        && let Some(message) = cause
                    {
                        callbacks.error(&connection.session, "connection_closed", &message);
                    }
                } else {
                    callbacks.fire(&connection.session, event).await;
                }
            }
        })
        .await;
}
