//! One UDP registrar binding per endpoint. All timers run on the signaling
//! task, so closing or replacing the binding leaves no renewal tasks behind.
use super::{
    Command, SipDigestAuth, SipVoiceBackend, auth,
    signaling::{self, Endpoint, Retry},
};
use aiosipua::{
    headers::{Address, bracket},
    registration::{self, Decision, Registration},
    wire::{Message, StartLine},
};
use roomkit::ChannelError;
use std::{net::SocketAddr, time::Duration};
use tokio::{
    net::UdpSocket,
    sync::oneshot,
    time::{Instant, timeout},
};

const TIMEOUT: Duration = Duration::from_secs(5);
const BACKOFF: Duration = Duration::from_secs(30);
type Result<T = ()> = std::result::Result<T, ChannelError>;

/// Settings for a registration with a PBX.
#[derive(Clone, Debug)]
pub struct RegisterOptions {
    /// Optional SIP domain. Defaults to the registrar address.
    pub domain: Option<String>,
    /// Requested lifetime in seconds.
    pub expires: u32,
}
impl Default for RegisterOptions {
    fn default() -> Self {
        Self {
            domain: None,
            expires: 300,
        }
    }
}

impl SipVoiceBackend {
    /// Register this phone and automatically refresh its contact.
    ///
    /// # Errors
    /// Returns an error if the backend is stopped, the peer rejects the request,
    /// or the first registration does not complete within five seconds.
    pub async fn register(
        &self,
        registrar_addr: SocketAddr,
        username: &str,
        password: &str,
        options: RegisterOptions,
    ) -> Result {
        let (result, response) = oneshot::channel();
        if !auth::valid_field(username)
            || username.contains(['@', '<', '>', ':', ';', '?', ' '])
            || options.expires == 0
        {
            return Err("invalid SIP account or registration lifetime".into());
        }
        let domain = options
            .domain
            .unwrap_or_else(|| bracket(&registrar_addr.ip().to_string()));
        if !auth::valid_field(&domain) || domain.contains(['@', '<', '>', ';', '?', ' ']) {
            return Err("invalid SIP registration domain".into());
        }
        let account = Account {
            peer: registrar_addr,
            username: username.into(),
            domain,
            expires: options.expires,
            auth: SipDigestAuth::new(username, password),
            result,
        };
        self.commands()?
            .send(Command::Register(Box::new(account)))
            .await
            .map_err(|_| "SIP backend is stopped")?;
        response.await?
    }
}

pub(super) struct Account {
    peer: SocketAddr,
    username: String,
    domain: String,
    expires: u32,
    auth: SipDigestAuth,
    result: oneshot::Sender<Result>,
}

struct Pending {
    request: Message,
    retry: Retry,
    authenticated: bool,
    increased: bool,
}

struct Binding {
    peer: SocketAddr,
    auth: SipDigestAuth,
    registration: Registration,
    expires: u32,
    first: Option<oneshot::Sender<Result>>,
    pending: Option<Pending>,
    refresh: Instant,
    registered: bool,
}

impl Binding {
    fn send(
        &mut self,
        endpoint: &Endpoint,
        challenge: Option<&Message>,
        increased: bool,
        deadline: Instant,
    ) -> Result {
        let mut request = self
            .registration
            .request(&endpoint.route(self.peer)?.via(), self.expires.into())?;
        if let Some(reply) = challenge {
            self.auth.authorize(&mut request, reply)?;
        }
        endpoint.send(self.peer, &request)?;
        let retry = Retry::until(deadline);
        self.pending = Some(Pending {
            request,
            retry,
            authenticated: challenge.is_some(),
            increased,
        });
        Ok(())
    }

    fn begin(&mut self, endpoint: &Endpoint) -> Result {
        self.send(endpoint, None, false, Instant::now() + TIMEOUT)
    }

    fn tick(&mut self, endpoint: &Endpoint, now: Instant) -> Result {
        let Some(pending) = self.pending.as_mut() else {
            if now >= self.refresh {
                self.begin(endpoint)?;
            }
            return Ok(());
        };
        if now >= pending.retry.deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "SIP REGISTER timed out",
            )
            .into());
        }
        if pending.retry.due(now) {
            endpoint.send(self.peer, &pending.request)?;
        }
        Ok(())
    }

    fn receive(&mut self, endpoint: &Endpoint, peer: SocketAddr, msg: &Message) -> Result {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        let StartLine::Response { status, .. } = msg.start else {
            return Ok(());
        };
        if self.peer != peer
            || msg.first("call-id") != Some(&self.registration.call_id)
            || !signaling::same_transaction(&pending.request, msg)
        {
            return Ok(());
        }
        let deadline = pending.retry.deadline;
        match registration::decide(
            status,
            !pending.authenticated,
            self.expires.into(),
            pending.increased,
            msg.first("min-expires").unwrap_or_default(),
        ) {
            Decision::Pending => Ok(()),
            Decision::Authenticate => self.send(endpoint, Some(msg), pending.increased, deadline),
            Decision::Retry(minimum) => {
                self.expires = u32::try_from(minimum)?;
                self.send(endpoint, None, true, deadline)
            }
            Decision::Success => self.accept(msg),
            Decision::Fail => Err(format!("REGISTER failed: {status}").into()),
        }
    }

    fn accept(&mut self, msg: &Message) -> Result {
        self.pending = None;
        if self.expires == 0 {
            self.registered = false;
            return Ok(());
        }
        let contacts: Vec<_> = msg
            .headers
            .iter()
            .filter(|(name, _)| aiosipua::wire::expand(name).eq_ignore_ascii_case("contact"))
            .filter(|(_, v)| Address::parse(v).uri.to_string() == self.registration.contact)
            .map(|(_, value)| value.clone())
            .collect();
        if msg.first("contact").is_some() && contacts.is_empty() {
            return Err("registrar did not confirm the requested contact".into());
        }
        let granted = u32::try_from(registration::granted(
            &contacts,
            msg.first("expires"),
            self.expires.into(),
        ))?;
        if granted == 0 {
            return Err("SIP registration already expired".into());
        }
        self.registered = true;
        self.refresh = Instant::now() + Duration::from_millis(u64::from(granted) * 800);
        if let Some(first) = self.first.take() {
            drop(first.send(Ok(())));
        }
        Ok(())
    }

    async fn end(mut self, endpoint: &Endpoint, socket: &UdpSocket) -> Result {
        if !self.registered {
            return Ok(());
        }
        self.expires = 0;
        self.begin(endpoint)?;
        let mut buf = vec![0; 65536];
        while self.pending.is_some() {
            let (len, peer) = socket.recv_from(&mut buf).await?;
            if peer == self.peer
                && let Some(msg) = buf.get(..len).and_then(|b| signaling::parse(b, peer))
            {
                self.receive(endpoint, peer, &msg)?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Registrar(Option<Binding>);

impl Registrar {
    pub(super) fn register(&mut self, endpoint: &Endpoint, account: Account) {
        let route = match endpoint.route(account.peer) {
            Ok(route) => route,
            Err(err) => {
                drop(account.result.send(Err(err)));
                return;
            }
        };
        let mut registration = Registration::new(
            &format!("sip:{}@{}", account.username, account.domain),
            &route.signaling.ip().to_string(),
            route.signaling.port().into(),
            &signaling::token(),
            &signaling::token(),
        );
        registration.registrar = format!("sip:{}", account.domain);
        if let Some(old) = self.0.take()
            && let Some(first) = old.first
        {
            drop(first.send(Err("SIP registration replaced".into())));
        }
        self.0 = Some(Binding {
            peer: account.peer,
            auth: account.auth,
            registration,
            expires: account.expires,
            first: Some(account.result),
            pending: None,
            refresh: Instant::now(),
            registered: false,
        });
        self.tick(endpoint, Instant::now());
    }

    fn process(&mut self, operation: impl FnOnce(&mut Binding) -> Result) {
        let Some(binding) = self.0.as_mut() else {
            return;
        };
        if binding
            .first
            .as_ref()
            .is_some_and(oneshot::Sender::is_closed)
        {
            self.0 = None;
            return;
        }
        if let Err(err) = operation(binding) {
            if let Some(first) = binding.first.take() {
                drop(first.send(Err(err)));
                self.0 = None;
            } else {
                binding.pending = None;
                binding.refresh = Instant::now() + BACKOFF;
                tracing::warn!("SIP renewal failed, retrying in 30 seconds");
            }
        }
    }

    pub(super) fn tick(&mut self, endpoint: &Endpoint, now: Instant) {
        self.process(|binding| binding.tick(endpoint, now));
    }

    pub(super) fn receive(&mut self, endpoint: &Endpoint, peer: SocketAddr, msg: &Message) {
        self.process(|binding| binding.receive(endpoint, peer, msg));
    }

    pub(super) async fn close(&mut self, endpoint: &Endpoint, socket: &UdpSocket) {
        if let Some(binding) = self.0.take()
            && !matches!(
                timeout(Duration::from_secs(1), binding.end(endpoint, socket)).await,
                Ok(Ok(()))
            )
        {
            tracing::debug!("SIP unregister was not confirmed");
        }
    }
}
