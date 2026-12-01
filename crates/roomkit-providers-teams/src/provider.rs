//! The Bot Framework's Teams provider: Python's `BotFrameworkTeamsProvider`.
//!
//! Its check of a request's token (`verify_signature`) is Python's, as
//! Python's is botbuilder's adapter's ([`crate::auth`]): it reads the keys
//! Microsoft publishes, fetched as Python fetches them, each document with
//! a wait of 10 seconds at most, and kept a day.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::HeaderMap;
use roomkit::ChannelError;
use roomkit::providers::teams::TeamsProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ProviderResult, RoomEvent};
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde_json::{Map, Value};

use crate::auth::{Instant, Keys, verify_authorization};
use crate::connector::Connector;
use crate::reference::{kept_of, raised};
use crate::{ConversationReferenceStore, InMemoryConversationReferenceStore, TeamsConfig};

/// The name of the provider's failures.
const PROVIDER: &str = "teams";

/// The name `RoomKit` knows the provider by: Python's class.
pub(crate) const NAME: &str = "BotFrameworkTeamsProvider";

/// What draws the id of the activity botbuilder continues a conversation
/// on.
pub(crate) type Ids = Arc<dyn Fn() -> String + Send + Sync>;

/// The longest wait for an OpenID configuration or a JWKS: Python's
/// `_METADATA_TIMEOUT`.
const METADATA_TIMEOUT: Duration = Duration::from_secs(10);

/// No document is asked again: Python's `urlopen` makes one try.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The instant the keys' clock counts from: any start, since the clock
/// reads only how long ago keys were fetched.
static KEYS_CLOCK: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);

/// The keywords of [`BotFrameworkTeams::new`]: Python's
/// `conversation_store=None`.
#[derive(Clone, Default)]
pub struct BotFrameworkTeamsOptions {
    /// Where the provider keeps the conversations it can send to: an
    /// [`InMemoryConversationReferenceStore`] unless given.
    pub conversation_store: Option<Arc<dyn ConversationReferenceStore>>,
}

impl std::fmt::Debug for BotFrameworkTeamsOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let given = self.conversation_store.as_ref().map(|_| "given");
        f.debug_struct("BotFrameworkTeamsOptions")
            .field("conversation_store", &given)
            .finish()
    }
}

/// The Bot Framework's Teams provider: Python's `BotFrameworkTeamsProvider`.
/// Its clones share its keys, its store and whether it is closed.
#[derive(Clone)]
pub struct BotFrameworkTeams {
    config: Arc<TeamsConfig>,
    store: Arc<dyn ConversationReferenceStore>,
    closed: Arc<AtomicBool>,
    connector: Connector,
    /// The ids of the activities botbuilder continues conversations on.
    ids: Ids,
    keys: Arc<Mutex<Keys>>,
    metadata: Settings,
    /// Where a test serves Microsoft's documents, over plain HTTP.
    #[cfg(test)]
    metadata_at: Option<std::net::SocketAddr>,
    /// The instant a test reads tokens against, in seconds since the epoch.
    #[cfg(test)]
    now: Option<f64>,
}

impl std::fmt::Debug for BotFrameworkTeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotFrameworkTeams")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl BotFrameworkTeams {
    /// The provider for `config`, keeping its conversations where
    /// `options` says.
    ///
    /// # Errors
    ///
    /// A configuration Python's validator refuses, in its words.
    pub fn new(
        config: TeamsConfig,
        options: BotFrameworkTeamsOptions,
    ) -> Result<Self, ProviderError> {
        Self::built(config, options).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: TeamsConfig, options: BotFrameworkTeamsOptions) -> Result<Self, Failure> {
        config.validate().map_err(Failure::before_request)?;
        let metadata = Settings {
            timeouts: Timeouts::new(METADATA_TIMEOUT, METADATA_TIMEOUT)?,
            max_retries: 0,
            retry: RETRY,
            refused: |status, _| {
                Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
            },
            tried_again: tried_again!("roomkit::providers::teams"),
        };
        let store = options
            .conversation_store
            .unwrap_or_else(|| Arc::new(InMemoryConversationReferenceStore::new()));
        let connector = Connector::of(&config)?;
        Ok(Self {
            config: Arc::new(config),
            store,
            closed: Arc::default(),
            connector,
            ids: Arc::new(drawn_id),
            keys: Arc::default(),
            metadata,
            #[cfg(test)]
            metadata_at: None,
            #[cfg(test)]
            now: None,
        })
    }

    /// What the provider is configured with.
    pub(crate) fn config(&self) -> &TeamsConfig {
        &self.config
    }

    /// The connector the provider calls.
    pub(crate) const fn connector(&self) -> &Connector {
        &self.connector
    }

    /// The id of an activity botbuilder continues a conversation on.
    pub(crate) fn continuation_id(&self) -> String {
        (self.ids)()
    }

    /// Where the provider keeps the conversations it can send to: Python's
    /// `conversation_store`.
    ///
    /// # Errors
    ///
    /// Python's `RuntimeError`, once the provider is closed.
    pub fn conversation_store(&self) -> Result<Arc<dyn ConversationReferenceStore>, ChannelError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(raised(
                "RuntimeError",
                "BotFrameworkTeamsProvider has been closed".to_owned(),
            ));
        }
        Ok(Arc::clone(&self.store))
    }

    /// Keeps the conversation reference of `activity`, an activity the bot
    /// received as the request body's JSON, under its conversation's id:
    /// Python's `save_conversation_reference`, which keeps what botbuilder
    /// reads of it ([`crate::reference`]). An activity whose conversation
    /// names no id keeps nothing.
    ///
    /// # Errors
    ///
    /// What Python raises of an activity botbuilder cannot read, or of a
    /// closed provider; what the store fails with.
    pub async fn save_conversation_reference(
        &self,
        activity: &Map<String, Value>,
    ) -> Result<(), ChannelError> {
        let Some((key, reference)) = kept_of(activity)? else {
            return Ok(());
        };
        self.conversation_store()?.save(&key, reference).await
    }

    /// Whether `signature`, a request's `Authorization` header (`Bearer
    /// <token>`) or the bare token, authenticates `payload`, the request's
    /// body: Python's `verify_signature`, which gives the verdict of
    /// botbuilder's adapter. A channel's token must name the `serviceUrl`
    /// the body carries.
    ///
    /// It fetches Microsoft's signing keys when it keeps none of a day,
    /// blocking for as long as that takes (10 seconds a document at most),
    /// as Python's does: an asynchronous caller runs it where blocking is
    /// allowed (`tokio::task::spawn_blocking`). A document that cannot be
    /// had refuses the request.
    #[must_use]
    pub fn verify_signature(&self, payload: &[u8], signature: &str) -> bool {
        let mut keys = self.kept().clone();
        #[cfg(test)]
        let now = self.now.unwrap_or_else(system_now);
        #[cfg(not(test))]
        let now = system_now();
        let mut fetch = |url: &str| self.fetched(url);
        let mut at = Instant {
            now,
            keys_now: KEYS_CLOCK.elapsed().as_secs_f64(),
            fetch: &mut fetch,
        };
        let app_id = &self.config.app_id;
        let decided = verify_authorization(signature, payload, app_id, &mut keys, &mut at);
        self.kept().merge(keys);
        decided
    }

    /// The keys kept, a check that panicked while it held them still
    /// leaving them readable.
    fn kept(&self) -> std::sync::MutexGuard<'_, Keys> {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The JSON document at `url`, fetched on a thread of its own, with a
    /// client of its own: the caller may be within an asynchronous runtime,
    /// where no other could be blocked on.
    fn fetched(&self, url: &str) -> Result<Value, String> {
        let settings = self.metadata;
        let url = url.to_owned();
        #[cfg(test)]
        let fake = self.metadata_at;
        #[cfg(not(test))]
        let fake = None;
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            runtime.block_on(fetch(settings, &url, fake))
        })
        .join()
        .map_err(|_| "the fetch's thread panicked".to_owned())?
    }
}

#[cfg(test)]
impl BotFrameworkTeams {
    /// The provider as a test drives it: Microsoft's endpoints served by
    /// `fake`, over plain HTTP; the clock and the waits `pace` gives; the
    /// ids of its assertions drawn from `assertion_ids`, those of its
    /// continuations from `continuation_ids`.
    pub(crate) fn faked(
        mut self,
        fake: std::net::SocketAddr,
        pace: roomkit_providers_client::Pace,
        assertion_ids: Ids,
        continuation_ids: Ids,
    ) -> Self {
        self.connector = self.connector.faked(fake, pace, assertion_ids).unwrap();
        self.ids = continuation_ids;
        self
    }
}

impl TeamsProvider for BotFrameworkTeams {
    fn name(&self) -> &str {
        NAME
    }

    fn send<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
    ) -> impl Future<Output = Result<ProviderResult, ChannelError>> + Send + 'a {
        self.sent(event, to)
    }

    fn verify_signature(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        Ok(Self::verify_signature(self, payload, signature))
    }

    /// Python's `close`, which lets the provider's store go: what reads it
    /// after fails.
    fn close(&self) -> impl Future<Output = ()> + Send {
        self.closed.store(true, Ordering::Release);
        std::future::ready(())
    }
}

/// A random id, as Python's `uuid.uuid4()` writes one.
fn drawn_id() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    use std::fmt::Write as _;
    let mut bytes = [0_u8; 16];
    // A failure of the system's random source leaves zeros, still an id.
    let _drawn = SystemRandom::new().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut written = String::with_capacity(36);
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            written.push('-');
        }
        // Writing to a `String` does not fail.
        let _infallible = write!(written, "{byte:02x}");
    }
    written
}

/// The instant tokens are read against, in seconds since the epoch.
fn system_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// The JSON document at `url`, asked once; at `fake` instead, over plain
/// HTTP, for a test.
async fn fetch(
    settings: Settings,
    url: &str,
    fake: Option<std::net::SocketAddr>,
) -> Result<Value, String> {
    let mut client = Client::new(settings).map_err(|_| "no client could be built".to_owned())?;
    let mut url = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
    if let Some(fake) = fake {
        moved(&mut client, &mut url, fake)?;
    }
    let headers = HeaderMap::new();
    let call = Call {
        url: &url,
        headers: &headers,
        body: None,
        token: None,
    };
    let (body, _) = client
        .send(call)
        .await
        .map_err(|_| "the document could not be had".to_owned())?;
    serde_json::from_slice(&body).map_err(|error| error.to_string())
}

#[cfg(test)]
fn moved(
    client: &mut Client,
    url: &mut reqwest::Url,
    fake: std::net::SocketAddr,
) -> Result<(), String> {
    if client.pointed_at([url], fake) {
        Ok(())
    } else {
        Err("the URL is not moved to the fake".to_owned())
    }
}

#[cfg(not(test))]
fn moved(_: &mut Client, _: &mut reqwest::Url, _: std::net::SocketAddr) -> Result<(), String> {
    Err("no fake outside a test".to_owned())
}

#[cfg(test)]
mod tests {
    use roomkit_providers_client::harness::fake::{Fake, Reply};
    use serde_json::json;

    use super::*;

    const SIGNATURES: &str = include_str!("../tests/fixtures/python_teams_signature_cases.json");

    /// A signature case of the fixture: its header, its body, its instant,
    /// and its documents in the order a check fetches them.
    fn case(name: &str) -> (String, Vec<u8>, f64, Vec<Value>) {
        let fixture: Value = serde_json::from_str(SIGNATURES).unwrap();
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        let request = &case["request"];
        let documents = &request["documents"];
        let fetched = case["expected"]["fetched"].as_array().unwrap();
        let served = fetched
            .iter()
            .map(|url| documents[url.as_str().unwrap()].clone())
            .collect();
        (
            request["signature"].as_str().unwrap().to_owned(),
            request["payload"]["text"]
                .as_str()
                .unwrap()
                .as_bytes()
                .to_vec(),
            request["now"].as_f64().unwrap(),
            served,
        )
    }

    fn provider(fake: &Fake, now: f64) -> BotFrameworkTeams {
        let config = TeamsConfig {
            app_password: Some("placeholder-not-a-secret".to_owned()),
            ..TeamsConfig::new("app-1")
        };
        let mut provider =
            BotFrameworkTeams::new(config, BotFrameworkTeamsOptions::default()).unwrap();
        provider.metadata_at = Some(fake.address);
        provider.now = Some(now);
        provider
    }

    // The provider fetches Microsoft's documents over HTTP, from a thread
    // of its own while its caller blocks, and keeps the keys: a second
    // check fetches nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_check_fetches_the_keys_once_and_keeps_them() {
        let (signature, body, now, served) = case("a_channel_token");
        let replies = served
            .iter()
            .map(|document| Reply::json(200, document.to_string()))
            .collect();
        let fake = Fake::serving(replies).await;
        let provider = provider(&fake, now);
        let checked = provider.clone();
        let (first, second) = tokio::task::spawn_blocking(move || {
            let first = checked.verify_signature(&body, &signature);
            (first, checked.verify_signature(&body, &signature))
        })
        .await
        .unwrap();
        assert!(first && second);
        let asked: Vec<String> = fake.seen().iter().map(|seen| seen.target.clone()).collect();
        assert_eq!(
            asked,
            [
                "/v1/.well-known/openidconfiguration",
                "/v1/.well-known/keys"
            ]
        );
    }

    // A document that cannot be had refuses the request, and keeps nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_fetch_refuses_the_request() {
        let (signature, body, now, _) = case("a_channel_token");
        let fake = Fake::serving(vec![Reply::json(503, json!({}).to_string())]).await;
        let provider = provider(&fake, now);
        let decided =
            tokio::task::spawn_blocking(move || provider.verify_signature(&body, &signature))
                .await
                .unwrap();
        assert!(!decided);
    }
}
