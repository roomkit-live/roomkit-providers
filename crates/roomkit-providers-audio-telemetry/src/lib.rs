//! Passive, bounded audio telemetry for one explicitly selected PCM track.
//! A slow or unavailable monitor never makes the voice callback wait for I/O.
#![forbid(unsafe_code)]

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures_util::stream;
use reqwest::{Body, Client, Url, redirect::Policy};
use roomkit::voice::{
    AudioFrame, AudioFrameOptions, ResamplerProvider, pipeline::SincResamplerProvider,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

const QUEUE: usize = 32;
const MAX_BYTES: usize = 192_000;
const DRAIN: Duration = Duration::from_secs(3);

/// Upload failures never include the destination, labels or a server response body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Invalid endpoint, label, rate or offset.
    #[error("invalid audio telemetry endpoint, label, sample rate or offset")]
    Configuration,
    /// No runtime or HTTP client available.
    #[error("could not start the audio telemetry worker")]
    Startup,
    /// The input changed format or a frame exceeded the size limit.
    #[error("expected aligned PCM at the configured rate, up to 192000 bytes per frame")]
    Format,
    /// The receiver could not keep up.
    #[error("audio telemetry queue full")]
    Overflow,
    /// The connection ended before the upload completed.
    #[error("audio telemetry upload failed")]
    Transport,
    /// The endpoint refused the upload.
    #[error("audio telemetry server returned HTTP {0}")]
    Status(u16),
    /// Closing the upload took too long.
    #[error("audio telemetry shutdown timed out")]
    Timeout,
}

// Only copy the samples. The session, timestamps and metadata never enter the queue.
struct Block {
    data: Vec<u8>,
    channels: u16,
    width: u16,
}

impl Block {
    fn l16(self, rate: u32) -> Result<Vec<u8>, Error> {
        let mut bytes = if (self.channels, self.width) == (1, 2) {
            self.data
        } else {
            // Use RoomKit's own channel and signed-width conversion, off the
            // capture thread. At equal rates there is no resampling or history.
            let options = AudioFrameOptions {
                channels: self.channels,
                sample_width: self.width,
                sample_rate: rate,
                ..AudioFrameOptions::default()
            };
            let frame = AudioFrame::new(self.data.into(), options).map_err(|_| Error::Format)?;
            SincResamplerProvider::default()
                .resample(&frame, rate, 1, 2, "upload")
                .map_err(|_| Error::Format)?
                .data
                .to_vec()
        };
        for sample in bytes.as_chunks_mut::<2>().0 {
            sample.reverse();
        }
        Ok(bytes)
    }
}

struct Input {
    tx: Option<mpsc::Sender<Block>>,
    failure: Option<Error>,
}

struct Track {
    rate: u32,
    input: Mutex<Input>,
    stopping: CancellationToken,
    result: watch::Receiver<Option<Result<(), Error>>>,
}

impl Drop for Track {
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

/// A single upload. Clones feed the same track and share its shutdown.
///
/// Use one instance per source and direction. Only send authorized audio.
/// No room or participant information is sent implicitly.
#[derive(Clone)]
pub struct AudioTelemetry(Arc<Track>);

impl std::fmt::Debug for AudioTelemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioTelemetry")
            .field("sample_rate", &self.0.rate)
            .finish_non_exhaustive()
    }
}

impl AudioTelemetry {
    /// Start a worker on the current Tokio runtime. The first frame opens the POST.
    ///
    /// # Errors
    /// Returns an error for invalid settings or an unavailable runtime or client.
    pub fn new(
        endpoint: &str,
        source: &str,
        track: &str,
        sample_rate: u32,
        offset_ms: u64,
    ) -> Result<Self, Error> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| Error::Startup)?;
        let (provider, worker) = Self::prepare(endpoint, source, track, sample_rate, offset_ms)?;
        drop(runtime.spawn(worker));
        Ok(provider)
    }

    /// Build without spawning. The Python bridge runs the worker on its own runtime.
    ///
    /// # Errors
    /// Returns an error for invalid settings or an unavailable HTTP client.
    #[doc(hidden)]
    pub fn prepare(
        endpoint: &str,
        source: &str,
        track: &str,
        sample_rate: u32,
        offset_ms: u64,
    ) -> Result<(Self, impl Future<Output = ()> + Send + 'static + use<>), Error> {
        let mut url = Url::parse(endpoint).map_err(|_| Error::Configuration)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(
                sample_rate,
                8000 | 11025 | 16000 | 22050 | 24000 | 32000 | 44100 | 48000
            )
            || offset_ms > (1 << 53) - 1
            || ![source, track].into_iter().all(valid_label)
        {
            return Err(Error::Configuration);
        }
        url.query_pairs_mut()
            .append_pair("source", source)
            .append_pair("track", track)
            .append_pair("offset_ms", &offset_ms.to_string());
        // Audio goes only to the configured destination, never via an ambient proxy
        // or a redirect supplied by the receiver.
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(DRAIN)
            .tls_backend_preconfigured(
                roomkit_providers_http::tls_config().map_err(|_| Error::Startup)?,
            )
            .build()
            .map_err(|_| Error::Startup)?;
        let (tx, rx) = mpsc::channel(QUEUE);
        let (done, result) = watch::channel(None);
        let stopping = CancellationToken::new();
        let provider = Self(Arc::new(Track {
            rate: sample_rate,
            input: Mutex::new(Input {
                tx: Some(tx),
                failure: None,
            }),
            stopping: stopping.clone(),
            result,
        }));
        let worker = async move {
            let upload = upload(client, url, sample_rate, rx);
            tokio::pin!(upload);
            let outcome = tokio::select! {
                result = &mut upload => result,
                () = stopping.cancelled() => tokio::time::timeout(DRAIN, upload)
                    .await.unwrap_or(Err(Error::Timeout)),
            };
            done.send_replace(Some(outcome));
        };
        Ok((provider, worker))
    }

    /// Queue a RoomKit PCM frame (8/16/32-bit, mono or stereo). Stereo is
    /// mixed to mono. Returns false if this track has stopped.
    pub fn push_frame(&self, frame: &AudioFrame) -> bool {
        self.push(
            &frame.data,
            frame.sample_rate,
            frame.channels,
            frame.sample_width,
        )
    }

    /// Queue mono, little-endian PCM16 from any backend. A false return ends
    /// this track. Open another with a new offset after a discontinuity.
    pub fn push_pcm(&self, data: &[u8], sample_rate: u32) -> bool {
        self.push(data, sample_rate, 1, 2)
    }

    /// Accept a frame across a language boundary without rebuilding its metadata.
    #[doc(hidden)]
    pub fn push(&self, data: &[u8], rate: u32, channels: u16, width: u16) -> bool {
        let mut input = self.0.input.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(tx) = &input.tx else {
            return false;
        };
        let error = if rate != self.0.rate
            || !matches!(channels, 1 | 2)
            || !matches!(width, 1 | 2 | 4)
            || data.len() > MAX_BYTES
            || !data.len().is_multiple_of(usize::from(channels * width))
        {
            Error::Format
        } else if data.is_empty() {
            return !tx.is_closed();
        } else {
            match tx.try_reserve() {
                Ok(permit) => {
                    permit.send(Block {
                        data: data.to_vec(),
                        channels,
                        width,
                    });
                    return true;
                }
                Err(mpsc::error::TrySendError::Full(())) => Error::Overflow,
                Err(mpsc::error::TrySendError::Closed(())) => return false,
            }
        };
        // Never silently splice audio across a lost frame.
        input.failure = Some(error);
        input.tx = None;
        self.0.stopping.cancel();
        false
    }

    /// Finish the request and wait up to three seconds for the server.
    /// Further calls return the same result.
    ///
    /// # Errors
    /// Surfaces rejected frames, overload, timeout and transport failures.
    pub async fn close(&self) -> Result<(), Error> {
        let failure = {
            let mut input = self.0.input.lock().unwrap_or_else(PoisonError::into_inner);
            input.tx = None;
            input.failure
        };
        self.0.stopping.cancel();
        let mut done = self.0.result.clone();
        let result = done
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Error::Transport)?
            .unwrap_or(Err(Error::Transport));
        failure.map_or(result, Err)
    }
}

fn valid_label(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

async fn upload(
    client: Client,
    url: Url,
    rate: u32,
    mut rx: mpsc::Receiver<Block>,
) -> Result<(), Error> {
    let Some(first) = rx.recv().await else {
        return Ok(());
    };
    let (eof, mut drained) = tokio::sync::oneshot::channel();
    let chunks = stream::unfold(
        (Some(first), rx, eof),
        move |(first, mut rx, eof)| async move {
            let block = if let Some(block) = first {
                block
            } else if let Some(block) = rx.recv().await {
                block
            } else {
                let _ = eof.send(());
                return None;
            };
            Some((block.l16(rate), (None, rx, eof)))
        },
    );
    let response = client
        .post(url)
        .header(
            "Content-Type",
            format!("audio/L16; rate={rate}; channels=1"),
        )
        .body(Body::wrap_stream(chunks))
        .send()
        .await
        .map_err(|_| Error::Transport)?;
    if !response.status().is_success() {
        return Err(Error::Status(response.status().as_u16()));
    }
    // An early 2xx response can discard audio still waiting to be sent.
    drained.try_recv().map_err(|_| Error::Transport)
}

#[cfg(test)]
mod tests;
