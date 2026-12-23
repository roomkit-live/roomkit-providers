//! Negotiate the socket after seeing the first samples. Dropping the stream
//! cancels both directions, even when the microphone is still open.
use super::VoxtralSTTError;
use super::{
    Audio, AudioChunk, ChannelError, Result, Results, TranscriptionResult, VoxtralSTTConfig,
    VoxtralSTTProvider,
    audio::{self, Pcm},
    turns::Turns,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit_providers_client::realtime::{Socket, dial, send};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;

fn settings(cfg: &VoxtralSTTConfig, hint: Option<&str>, rate: u32) -> Result<Value> {
    let mut session = json!({"audio_format":{"encoding":"pcm_s16le","sample_rate":rate},
        "target_streaming_delay_ms":cfg.streaming_delay_ms});
    if let Some(lang) = cfg.language(hint)? {
        session["language"] = json!(lang);
    } else if !cfg.languages.is_empty() {
        session["languages"] = json!(cfg.languages);
    }
    if !cfg.context_bias.is_empty() {
        session["context_bias"] = json!(cfg.context_bias);
    }
    if let Some(turns) = &cfg.turn_detection {
        session["turn_detection"] = json!(turns);
    }
    if cfg.diarize {
        session["diarize"] = json!(true);
    }
    if !cfg.speaker_references.is_empty() {
        session["speaker_references"] = json!(cfg.clips());
    }
    Ok(json!({"type":"session.update","session":session}))
}

async fn receive(socket: &mut Socket) -> Result<Value> {
    loop {
        let data = match socket
            .next()
            .await
            .transpose()
            .map_err(|_| VoxtralSTTError::closed(None))?
        {
            Some(m @ (Message::Text(_) | Message::Binary(_))) => m.into_data(),
            Some(Message::Close(frame)) => {
                return Err(VoxtralSTTError::closed(frame.map(|f| f.code.into())).into());
            }
            None => return Err(VoxtralSTTError::closed(None).into()),
            _ => continue,
        };
        let event: Value = serde_json::from_slice(&data)?;
        if event["type"] == "error" {
            return Err(VoxtralSTTError::refused(None, &event["error"]).into());
        }
        return Ok(event);
    }
}

async fn open(provider: &VoxtralSTTProvider, update: &Value) -> Result<Socket> {
    let cfg = &provider.config;
    let mut url = reqwest::Url::parse(&provider.ws)?;
    url.query_pairs_mut()
        .append_pair("model", &cfg.realtime_model);
    let mut ws = dial(
        url.as_str(),
        "authorization",
        &format!("Bearer {}", cfg.key),
        "Voxtral",
    )
    .await
    .map_err(|e| {
        if e.is::<roomkit_providers_client::realtime::UpgradeRefusal>() {
            e
        } else {
            VoxtralSTTError::closed(None).into()
        }
    })?;
    let created = receive(&mut ws).await?;
    if created["type"] != "session.created"
        || !(created["session"].is_null() || created["session"].is_object())
    {
        return Err("Voxtral did not create a session".into());
    }
    send(&mut ws, update).await?;
    if receive(&mut ws).await?["type"] != "session.updated" {
        return Err("Voxtral did not accept the settings".into());
    }
    Ok(ws)
}

pub(super) fn recognize<'a>(
    provider: &'a VoxtralSTTProvider,
    mut audio: Audio<'a>,
    language: Option<&'a str>,
) -> Results<'a> {
    stream::once(async move {
        let first = loop {
            let Some(chunk) = audio.try_next().await? else {
                return Ok::<Results<'_>, ChannelError>(stream::empty().boxed());
            };
            if !chunk.data.is_empty() {
                break chunk;
            }
            if chunk.is_final {
                return Ok(stream::empty().boxed());
            }
        };
        let cfg = &provider.config;
        let mut pcm = Pcm::new(first.sample_rate)?;
        let final_chunk = first.is_final;
        let samples = pcm.push(&audio::frame(first)?)?;
        let update = settings(cfg, language, pcm.rate)?;
        let ws = timeout(
            Duration::from_secs_f64(cfg.handshake_timeout_s),
            open(provider, &update),
        )
        .await??;
        let mut session = Session {
            cfg,
            ws,
            pcm,
            audio,
            turns: Turns::default(),
            drain: None,
            done: false,
        };
        session.append(&samples.data).await?;
        if final_chunk {
            session.finish().await?;
        }
        Ok(stream::try_unfold(session, Session::next).boxed())
    })
    .try_flatten()
    .boxed()
}

struct Session<'a> {
    cfg: &'a VoxtralSTTConfig,
    ws: Socket,
    pcm: Pcm,
    audio: Audio<'a>,
    turns: Turns,
    drain: Option<Instant>,
    done: bool,
}

async fn wait(deadline: Option<Instant>) {
    if let Some(at) = deadline {
        sleep_until(at).await;
    } else {
        std::future::pending::<()>().await;
    }
}

impl Session<'_> {
    async fn write(&mut self, msg: &Value) -> Result<()> {
        timeout(
            Duration::from_secs_f64(self.cfg.final_timeout_s),
            send(&mut self.ws, msg),
        )
        .await?
    }
    async fn append(&mut self, bytes: &[u8]) -> Result<()> {
        // Bound the pre-roll to 100 ms per message.
        for piece in bytes.chunks(usize::try_from(self.pcm.rate / 10)? * 2) {
            self.write(&json!({"type":"input_audio.append","audio":STANDARD.encode(piece)}))
                .await?;
        }
        Ok(())
    }
    async fn finish(&mut self) -> Result<()> {
        if let Some(tail) = self.pcm.flush()? {
            self.append(&tail.data).await?;
        }
        self.write(&json!({"type":"input_audio.end"})).await?;
        self.drain = Some(Instant::now() + Duration::from_secs_f64(self.cfg.final_timeout_s));
        Ok(())
    }
    async fn input(&mut self, chunk: Option<AudioChunk>) -> Result<()> {
        if let Some(chunk) = chunk {
            let end = chunk.is_final;
            if !chunk.data.is_empty() {
                let samples = self.pcm.push(&audio::frame(chunk)?)?;
                self.append(&samples.data).await?;
            }
            if !end {
                return Ok(());
            }
        }
        self.finish().await
    }
    async fn next(mut self) -> Result<Option<(TranscriptionResult, Self)>> {
        loop {
            if let Some(result) = self.turns.ready.pop_front() {
                return Ok(Some((result, self)));
            }
            if self.done {
                return Ok(None);
            }
            tokio::select! {
                ()=wait(self.drain)=>return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
                ()=wait(self.turns.deadline)=>self.turns.close(self.cfg),
                chunk=self.audio.try_next(),if self.drain.is_none()=>self.input(chunk?).await?,
                message=receive(&mut self.ws)=>{
                    let event=message?;
                    self.done=event["type"]=="transcription.done";
                    if self.turns.feed(self.cfg,&event,self.drain.is_none())?{
                        self.write(&json!({"type":"input_audio.flush_now"})).await?;
                    }
                }
            }
        }
    }
}
