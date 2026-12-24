//! PCM validation and bounded, cancellable I/O for remote speech providers.
use crate::Audio;
use futures_util::{
    SinkExt, StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, TranscriptionResult},
};
use roomkit_providers_client::realtime::{Socket, send};
use serde_json::Value;
use std::time::Duration;
use tokio::{
    sync::OnceCell,
    time::{Instant, timeout_at},
};
use tokio_tungstenite::tungstenite::Message;

type Result<T> = std::result::Result<T, ChannelError>;
/// Transcription hypotheses and committed turns.
pub type Results<'a> = BoxStream<'a, Result<TranscriptionResult>>;

/// Reusable authenticated HTTP requests. Keep secrets out of errors and redirects.
pub struct Http {
    header: reqwest::header::HeaderName,
    read_timeout: Option<Duration>,
    auth: reqwest::header::HeaderValue,
    connect_timeout: Option<Duration>,
    client: OnceCell<reqwest::Client>,
}
impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Http(..)")
    }
}

impl Http {
    /// # Errors
    /// Rejects missing credentials or invalid header characters.
    pub fn new(scheme: &str, key: &str) -> Result<Self> {
        Self::with_header(reqwest::header::AUTHORIZATION, scheme, key)
    }
    /// Use a custom credential header, with an optional scheme.
    ///
    /// # Errors
    /// Rejects empty keys and invalid header characters.
    pub fn with_header(
        header: reqwest::header::HeaderName,
        scheme: &str,
        key: &str,
    ) -> Result<Self> {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("invalid speech API key".into());
        }
        let value = if scheme.is_empty() {
            key.to_owned()
        } else {
            format!("{scheme} {key}")
        };
        let mut auth = reqwest::header::HeaderValue::from_str(&value)?;
        auth.set_sensitive(true);
        Ok(Self {
            header,
            read_timeout: None,
            auth,
            connect_timeout: None,
            client: OnceCell::new(),
        })
    }
    /// Set the connection budget before the first request.
    #[must_use]
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }

    /// # Errors
    /// Fails if the system TLS configuration is unavailable.
    pub async fn post(&self, url: &str) -> Result<reqwest::RequestBuilder> {
        self.request(reqwest::Method::POST, url).await
    }
    /// Fetch an authenticated catalogue.
    ///
    /// # Errors
    /// Fails if the system TLS configuration is unavailable.
    pub async fn get(&self, url: &str) -> Result<reqwest::RequestBuilder> {
        self.request(reqwest::Method::GET, url).await
    }

    /// # Errors
    /// Returns an error if the authenticated client cannot be built.
    pub async fn delete(&self, url: &str) -> Result<reqwest::RequestBuilder> {
        self.request(reqwest::Method::DELETE, url).await
    }
    /// Set separate connection and inactivity budgets in seconds.
    ///
    /// # Errors
    /// Rejects non-positive or unrepresentable timeouts.
    pub fn with_timeouts(mut self, connect: f64, read: f64) -> Result<Self> {
        fn seconds(value: f64) -> Result<Duration> {
            let duration = Duration::try_from_secs_f64(value)?;
            if duration.is_zero() || Instant::now().checked_add(duration).is_none() {
                return Err("invalid speech timeout".into());
            }
            Ok(duration)
        }
        self.connect_timeout = Some(seconds(connect)?);
        self.read_timeout = Some(seconds(read)?);
        Ok(self)
    }
    async fn request(&self, method: reqwest::Method, url: &str) -> Result<reqwest::RequestBuilder> {
        Ok(self
            .client()
            .await?
            .request(method, url)
            .header(self.header.clone(), self.auth.clone()))
    }

    /// Query a public catalogue without sending the service key.
    ///
    /// # Errors
    /// Fails if the system TLS configuration is unavailable.
    pub async fn public_get(&self, url: &str) -> Result<reqwest::RequestBuilder> {
        Ok(self.client().await?.get(url))
    }

    async fn client(&self) -> Result<&reqwest::Client> {
        self.client
            .get_or_try_init(|| async {
                let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
                let builder = reqwest::Client::builder();
                let builder = if let Some(timeout) = self.connect_timeout {
                    builder.connect_timeout(timeout)
                } else {
                    builder
                };
                let builder = if let Some(timeout) = self.read_timeout {
                    builder.read_timeout(timeout)
                } else {
                    builder.timeout(Duration::from_secs(90))
                };
                Ok::<_, ChannelError>(
                    builder
                        .tls_backend_preconfigured(tls)
                        .redirect(reqwest::redirect::Policy::none())
                        .build()?,
                )
            })
            .await
    }
}

/// # Errors
/// Requires a decoded mono PCM16 frame or chunk.
pub fn samples(audio: SttAudio) -> Result<AudioChunk> {
    let chunk = match audio {
        SttAudio::Chunk(c) => c,
        SttAudio::Frame(f) if f.sample_width == 2 => AudioChunk {
            sample_rate: f.sample_rate,
            channels: f.channels,
            ..AudioChunk::new(f.data)
        },
        SttAudio::Content(_) | SttAudio::Frame(_) => {
            return Err("pass decoded mono PCM16 audio".into());
        }
    };
    validate(&chunk, chunk.sample_rate)?;
    if chunk.data.is_empty() {
        return Err("empty speech input".into());
    }
    Ok(chunk)
}
fn validate(chunk: &AudioChunk, rate: u32) -> Result<()> {
    if rate == 0
        || chunk.sample_rate != rate
        || chunk.channels != 1
        || !matches!(chunk.format.as_str(), "pcm" | "pcm_s16le")
        || !chunk.data.len().is_multiple_of(2)
    {
        return Err("speech input requires mono PCM16 at a constant sample rate".into());
    }
    Ok(())
}

/// A single recognition session, owned by the output stream.
pub trait Wire: Send + Sized {
    /// Authorize, negotiate and accept the session.
    fn open(&self, rate: u32) -> impl Future<Output = Result<Socket>> + Send;
    /// Encode one block of decoded audio.
    fn audio(&self, chunk: AudioChunk) -> Message;
    /// Finish sending input while keeping the reader alive.
    fn finish(&self) -> Value;
    /// # Errors
    /// Reports malformed or refused responses. The flag ends the stream after this result.
    fn receive(&mut self, msg: &Value) -> Result<(Option<TranscriptionResult>, bool)>;
    /// Whether a normal WebSocket close is an end marker after input drains.
    fn close_completes(&self) -> bool {
        false
    }
}

struct Session<'a, W> {
    audio: Audio<'a>,
    socket: Socket,
    wire: W,
    rate: u32,
    drain: Option<Instant>,
    done: bool,
}

impl<W: Wire> Session<'_, W> {
    async fn append(&mut self, chunk: Option<AudioChunk>) -> Result<()> {
        let ended = chunk.as_ref().is_none_or(|c| c.is_final);
        if let Some(c) = chunk
            && !c.data.is_empty()
        {
            validate(&c, self.rate)?;
            tokio::time::timeout(
                Duration::from_secs(15),
                self.socket.send(self.wire.audio(c)),
            )
            .await??;
        }
        if ended {
            send(&mut self.socket, &self.wire.finish()).await?;
            self.drain = Some(Instant::now() + Duration::from_secs(30));
        }
        Ok(())
    }
    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>> {
        while !self.done {
            let deadline = self.drain;
            tokio::select! {
                chunk = self.audio.try_next(), if deadline.is_none() => {
                    self.append(chunk?).await?;
                }
                frame = self.socket.next() => match frame.transpose()? {
                    Some(Message::Text(text)) => {
                        let (item, done) = self.wire.receive(&serde_json::from_str(&text)?)?;
                        self.done = done;
                        if let Some(result) = item {
                            return Ok(Some((result, self)));
                        }
                    }
                    Some(Message::Close(code)) => {
                        if deadline.is_some() && self.wire.close_completes()
                            && code.is_none_or(|c| u16::from(c.code) == 1000)
                        {
                            return Ok(None);
                        }
                        return Err("recognition closed before completion".into());
                    }
                    None => return Err("recognition stream lost".into()),
                    Some(_) => {}
                },
                () = async {
                    if let Some(end) = deadline {
                        tokio::time::sleep_until(end).await;
                    }
                }, if deadline.is_some() => return Err("recognition drain timed out".into())
            }
        }
        Ok(None)
    }
}

/// Open only after receiving real samples. Dropping the results closes both sides.
pub fn recognize<'a, W: Wire + 'a>(mut audio: Audio<'a>, wire: W) -> Results<'a> {
    stream::once(async move {
        let first = loop {
            let Some(c) = audio.try_next().await? else {
                return Ok::<Results<'_>, ChannelError>(stream::empty().boxed());
            };
            if !c.data.is_empty() {
                break c;
            }
            if c.is_final {
                return Ok(stream::empty().boxed());
            }
        };
        let rate = first.sample_rate;
        validate(&first, rate)?;
        let socket =
            timeout_at(Instant::now() + Duration::from_secs(15), wire.open(rate)).await??;
        let mut session = Session {
            audio,
            socket,
            wire,
            rate,
            drain: None,
            done: false,
        };
        session.append(Some(first)).await?;
        Ok(stream::try_unfold(session, Session::next).boxed())
    })
    .try_flatten()
    .boxed()
}
