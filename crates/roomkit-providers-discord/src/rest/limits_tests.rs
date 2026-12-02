//! The rate limits of the bot's requests, as discord.py keeps them, on the
//! paths the capture does not reach: requests dropped, a global limit, a
//! bucket two routes share, the system's clock stepping.

use std::time::Duration;

use futures_util::FutureExt as _;
use roomkit_providers_client::harness::fake::{Fake, Reply};
use serde_json::json;

use super::{Payload, Rest, Route};
use crate::testing::{Waits, answer, paced};

/// The bot's REST API on `fake`, its waits kept.
fn rest_at(fake: &Fake, hold_first: bool) -> (Rest, Waits) {
    let mut rest = Rest::new("token").unwrap();
    rest.point_at(fake.address);
    let waits = paced(&mut rest.client, hold_first);
    (rest, waits)
}

/// An answer of success whose bucket has `remaining` of `limit` places
/// left, filled again in `reset_after` seconds.
fn limited(limit: &str, remaining: &str, reset_after: &str) -> Reply {
    let headers = [
        ("x-ratelimit-limit", limit),
        ("x-ratelimit-remaining", remaining),
        ("x-ratelimit-reset-after", reset_after),
    ];
    answer(200, &headers, &json!({"id": "1"}))
}

fn read(rest: &Rest, channel: &str) -> tokio::task::JoinHandle<bool> {
    let rest = rest.clone();
    let route = Route::channel(channel);
    tokio::spawn(async move { rest.request(&route, &Payload::default()).await.is_ok() })
}

// discord.py's `async with self._sleeping` frees the lock when the request
// waiting for its bucket's reset is cancelled: the next request that
// empties the bucket waits for its own reset, not answered 429 after.
#[tokio::test]
async fn a_request_dropped_while_its_bucket_refills_leaves_the_next_its_wait() {
    let fake = Fake::serving(vec![limited("1", "0", "4.5"), limited("1", "0", "2.5")]).await;
    let (rest, waits) = rest_at(&fake, true);
    let first = read(&rest, "1");
    waits.reached(1).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let second = rest
        .request(&Route::channel("1"), &Payload::default())
        .await;
    assert!(second.is_ok());
    let taken = waits.taken();
    assert_eq!(
        taken.last(),
        Some(&Duration::from_millis(2500)),
        "{taken:?}"
    );
}

// discord.py's `__aexit__` runs for a cancelled request too: a request
// dropped before its answer leaves its bucket as it found it, and the
// next is not held 30 s for a place no one frees.
#[tokio::test]
async fn a_request_dropped_before_its_answer_leaves_its_bucket_to_the_next() {
    let fake = Fake::serving(vec![Reply::Silent, answer(200, &[], &json!({}))]).await;
    let (rest, waits) = rest_at(&fake, false);
    let first = read(&rest, "1");
    fake.received().await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let second = rest
        .request(&Route::channel("1"), &Payload::default())
        .await;
    assert!(second.is_ok());
    let taken = waits.taken();
    assert!(taken.is_empty(), "the next request waited: {taken:?}");
}

// A request dropped while it waits to try again, its bucket left empty,
// still fills the bucket once its reset is waited, as discord.py's
// `__aexit__` does for a cancelled request: the next is not held for it.
#[tokio::test]
async fn a_request_dropped_after_emptying_its_bucket_fills_it_once_its_reset_is_waited() {
    let emptied = [
        ("x-ratelimit-limit", "1"),
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset-after", "2"),
    ];
    let replies = vec![
        answer(
            500,
            &emptied,
            &json!({"message": "500: Internal Server Error"}),
        ),
        answer(200, &[], &json!({})),
    ];
    let fake = Fake::serving(replies).await;
    let (rest, waits) = rest_at(&fake, true);
    let first = read(&rest, "1");
    waits.reached(1).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    // The dropped request's reset, waited in a task of its own: on this
    // test's one thread, that task has filled the bucket once its wait began.
    waits.reached(2).await;
    let second = rest
        .request(&Route::channel("1"), &Payload::default())
        .await;
    assert!(second.is_ok());
    let taken = waits.taken();
    assert_eq!(taken, [Duration::from_secs(1), Duration::from_secs(2)]);
    assert_eq!(fake.seen().len(), 2);
}

// A 429 Discord says is global holds every request of the bot until its
// `retry_after` is waited (discord.py's `_global_over`).
#[tokio::test]
async fn a_global_limit_holds_every_request_until_its_wait_ends() {
    let limited = json!({"message": "You are being rate limited.", "retry_after": 3.5,
                         "global": true});
    let replies = vec![
        answer(429, &[("via", "1.1 google")], &limited),
        answer(200, &[], &json!({})),
    ];
    let fake = Fake::serving(replies).await;
    let (rest, waits) = rest_at(&fake, true);
    let first = read(&rest, "1");
    waits.reached(1).await;
    let held = rest.limits.global_over().now_or_never().is_none();
    assert!(held, "a global limit holds no request back");
    waits.open();
    assert!(first.await.unwrap());
    assert!(rest.limits.global_over().now_or_never().is_some());
    assert_eq!(waits.taken(), [Duration::from_millis(3500)]);
}

// Two routes whose answers name the same bucket share it from then on, as
// discord.py keys a bucket by the hash Discord names: a request of one
// waits while a request of the other waits for the bucket's reset.
#[tokio::test]
async fn a_bucket_discord_names_is_shared_by_the_routes_it_names() {
    let named = |remaining: &str| {
        let headers = [
            ("x-ratelimit-bucket", "abc"),
            ("x-ratelimit-limit", "1"),
            ("x-ratelimit-remaining", remaining),
            ("x-ratelimit-reset-after", "6"),
        ];
        answer(200, &headers, &json!({"id": "1"}))
    };
    let fake = Fake::serving(vec![named("1"), named("0"), named("1")]).await;
    let (rest, waits) = rest_at(&fake, true);
    assert!(read(&rest, "1").await.unwrap());
    let sending = rest.clone();
    let sent = tokio::spawn(async move {
        let payload = Payload {
            content_type: Some("application/json".to_owned()),
            body: Some(b"{}".to_vec()),
        };
        sending.request(&Route::send("1"), &payload).await.is_ok()
    });
    waits.reached(1).await;
    let mut again = read(&rest, "1");
    tokio::select! {
        _ = &mut again => panic!("sent while the bucket both routes share waits for its reset"),
        () = waits.reached(2) => {
            // The second wait may be `again`'s own, after it was sent: only
            // two requests seen says it waits for the shared bucket.
            assert_eq!(fake.seen().len(), 2, "sent while the shared bucket waits");
        }
    }
    waits.open();
    assert!(sent.await.unwrap() && again.await.unwrap());
    assert_eq!(fake.seen().len(), 3);
}

// discord.py times a bucket on its loop's monotonic clock: a step of the
// system's clock moves no reset a request waits for.
#[tokio::test]
async fn a_bucket_is_timed_on_a_clock_the_system_s_steps_do_not_move() {
    let fake = Fake::serving(vec![limited("1", "0", "4.5"), answer(200, &[], &json!({}))]).await;
    let (rest, waits) = rest_at(&fake, true);
    let first = read(&rest, "1");
    waits.reached(1).await;
    waits.step_wall(-3600.0);
    let second = read(&rest, "1");
    waits.reached(2).await;
    let told = waits.taken()[1];
    assert!(
        told <= Duration::from_millis(4500),
        "the reset moved: {told:?}"
    );
    waits.open();
    assert!(first.await.unwrap() && second.await.unwrap());
}
