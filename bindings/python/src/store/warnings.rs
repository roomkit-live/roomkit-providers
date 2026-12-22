//! Pass the one safe diagnostic from a failed address lookup to Python.
//! Scope the subscriber to the future, leaving the host's subscriber alone.

use std::fmt::Debug;
use std::sync::{Arc, OnceLock};

use tracing::field::{Field, Visit};
use tracing::instrument::WithSubscriber;
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

#[derive(Default, Clone)]
struct Unreadable(Arc<OnceLock<String>>);

impl Visit for Unreadable {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "unreadable_identity" {
            drop(self.0.set(value.to_owned()));
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn Debug) {}
}

impl<S: Subscriber> Layer<S> for Unreadable {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if matches!(
            event.metadata().target(),
            "roomkit.store.sqlite" | "roomkit.store.postgres"
        ) {
            event.record(&mut self.clone());
        }
    }
}

pub(super) async fn lookup<F: Future>(call: F) -> (F::Output, Option<String>) {
    let warning = Unreadable::default();
    let subscriber = tracing_subscriber::registry().with(warning.clone());
    let result = call.with_subscriber(subscriber).await;
    (result, warning.0.get().cloned())
}
