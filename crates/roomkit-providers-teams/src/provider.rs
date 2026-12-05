//! The Bot Framework's Teams provider: Python's `BotFrameworkTeamsProvider`.
//!
//! Its check of a request's token (`verify_signature`) is Python's, as
//! Python's is botbuilder's adapter's ([`crate::auth`]), on the keys
//! Microsoft publishes, kept a day. It keeps the conversations it can send
//! to ([`crate::store`], [`crate::reference`]), sends to them
//! ([`crate::send`]), starts them ([`crate::create`]) and reads their roster
//! ([`crate::roster`]), through the connector of their service URL with the
//! bot's token ([`crate::connector`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use roomkit::ChannelError;
use roomkit::providers::teams::TeamsProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::TimedOutChanges;
use roomkit_providers_client::{Exit, Failure};
use serde_json::{Map, Value};

use crate::auth::Published;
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
    /// The keys Microsoft publishes, and how they are fetched.
    pub(crate) published: Published,
    /// The changes whose try timed out: Python's `_timed_out`.
    pub(crate) timed_out: Arc<TimedOutChanges>,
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
            published: Published::new()?,
            timed_out: Arc::default(),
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

    /// The conversation `activity` is in and the reference
    /// [`save_conversation_reference`](Self::save_conversation_reference)
    /// keeps of it, not kept: for a binding whose store is its host's.
    ///
    /// # Errors
    ///
    /// What Python raises of an activity botbuilder cannot read.
    #[doc(hidden)]
    pub fn conversation_reference_of(
        activity: &Map<String, Value>,
    ) -> Result<Option<(String, crate::Reference)>, ChannelError> {
        kept_of(activity)
    }

    /// Keeps the conversation reference of `activity`, an activity the bot
    /// received as the request body's JSON, under its conversation's id:
    /// Python's `save_conversation_reference`, which keeps what botbuilder
    /// reads of it with msrest. An activity whose conversation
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
        self.published
            .verified(payload, signature, &self.config.app_id)
    }
}

#[cfg(feature = "replay")]
impl BotFrameworkTeams {
    /// The provider a replay of recorded cases drives: Microsoft's endpoints
    /// served by `fake`, a loopback address, over plain HTTP; the clock at
    /// `clock`, seconds since 1970; the ids it draws minted as the capture
    /// minted them; the waits kept, which it gives back.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address.
    #[doc(hidden)]
    pub fn replaying(
        mut self,
        fake: std::net::SocketAddr,
        clock: f64,
    ) -> Result<(Self, roomkit_providers_client::ReplayWaits), ProviderError> {
        let replayed = self.connector.replaying(fake, clock, minted(4));
        let Some((connector, waits)) = replayed else {
            let failure = Failure::before_request("a replay's fake is a loopback address");
            return Err(Exit::unbuilt(PROVIDER, &failure));
        };
        self.connector = connector;
        self.ids = minted(1);
        self.published.metadata_at = Some(fake);
        self.published.now = Some(clock);
        Ok((self, waits))
    }
}

/// Ids minted as the capture mints them: `00000000-0000-{version}000-8000-`
/// and a count from 1, version 1 for a continuation's, 4 for an
/// assertion's.
#[cfg(any(test, feature = "replay"))]
pub(crate) fn minted(version: u8) -> Ids {
    let count = std::sync::Mutex::new(0_u64);
    Arc::new(move || {
        let mut count = count
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *count += 1;
        format!("00000000-0000-{version}000-8000-{count:012}")
    })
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

    /// Edits with `updateActivity` and deletes with `deleteActivity` (RFC
    /// Appendix A.6): Python's
    /// `BotFrameworkTeamsProvider.changes_by_provider_message_id`.
    fn changes_by_provider_message_id(&self) -> bool {
        true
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
