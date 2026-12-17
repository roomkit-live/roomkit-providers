//! What the crate's tests share: a fake server's answers, and a client
//! whose waits are kept, and held where a test says.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use roomkit_providers_client::harness::fake::{Body, Reply};
use roomkit_providers_client::{Client, Pace};
use serde_json::Value;
use tokio::sync::{Semaphore, watch};

/// How long a test waits for what it expects before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

/// The host's ECONNRESET number differs between Linux and macOS.
pub(crate) fn reset_code() -> i32 {
    let reset = (1..=20_000).find(|code| {
        std::io::Error::from_raw_os_error(*code).kind() == std::io::ErrorKind::ConnectionReset
    });
    reset.expect("the system names a connection reset")
}

/// An answer of `status` whose body is `body`, as JSON, with `headers`.
pub(crate) fn answer(status: u16, headers: &[(&str, &str)], body: &Value) -> Reply {
    let mut written = vec![("content-type".to_owned(), "application/json".to_owned())];
    written.extend(
        headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    Reply::Answer {
        status,
        headers: written,
        body: Body::Whole(body.to_string().into_bytes()),
    }
}

/// The waits a client took, and the clock it reads.
pub(crate) struct Waits {
    taken: Arc<Mutex<Vec<Duration>>>,
    started: watch::Receiver<usize>,
    gate: Arc<Semaphore>,
    /// The client's clock, in seconds since 1970, as `f64` bits.
    wall: Arc<AtomicU64>,
}

impl Waits {
    /// Each wait the client began, in order.
    pub(crate) fn taken(&self) -> Vec<Duration> {
        self.taken.lock().unwrap().clone()
    }

    /// Returns once the client began `count` waits.
    pub(crate) async fn reached(&self, count: usize) {
        let mut started = self.started.clone();
        let reached = started.wait_for(|started| *started >= count);
        let reached = tokio::time::timeout(PATIENCE, reached).await;
        assert!(reached.is_ok(), "{count} waits, where {:?}", self.taken());
    }

    /// Ends the first wait, which is held until then.
    pub(crate) fn open(&self) {
        self.gate.add_permits(1);
    }

    /// Steps the client's clock by `seconds`, as the system's clock steps.
    pub(crate) fn step_wall(&self, seconds: f64) {
        let wall = f64::from_bits(self.wall.load(Ordering::SeqCst)) + seconds;
        self.wall.store(wall.to_bits(), Ordering::SeqCst);
    }
}

/// Has `client` keep its waits, each over at once but the first, held
/// until [`Waits::open`] where `hold_first`; its clock fixed until a test
/// steps it.
pub(crate) fn paced(client: &mut Client, hold_first: bool) -> Waits {
    let taken = Arc::new(Mutex::new(Vec::new()));
    let (began, started) = watch::channel(0);
    let gate = Arc::new(Semaphore::new(0));
    let wall = Arc::new(AtomicU64::new(1_800_000_000.0_f64.to_bits()));
    let (kept, held, read) = (Arc::clone(&taken), Arc::clone(&gate), Arc::clone(&wall));
    client.set_pace(Pace {
        now: Arc::new(move || f64::from_bits(read.load(Ordering::SeqCst))),
        wait: Arc::new(move |wait| {
            let first = {
                let mut kept = kept.lock().unwrap();
                kept.push(wait);
                kept.len() == 1
            };
            began.send_modify(|began| *began += 1);
            let gate = Arc::clone(&held);
            Box::pin(async move {
                if hold_first && first {
                    gate.acquire().await.unwrap().forget();
                }
            })
        }),
    });
    Waits {
        taken,
        started,
        gate,
        wall,
    }
}
