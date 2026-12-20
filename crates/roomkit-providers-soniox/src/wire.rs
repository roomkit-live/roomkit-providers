//! Project-key admission and interaction messages.
#![expect(
    clippy::indexing_slicing,
    reason = "serde_json reads missing keys as null and writes target locally constructed objects"
)]
use super::{Result, SonioxOmnioConfig};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use futures_util::{SinkExt, TryStreamExt};
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Socket, dial, function_arguments, send};
use roomkit_realtime::{
    ConnectOptions,
    TranscriptionRole::{Assistant, User},
};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

pub(super) fn create(config: &SonioxOmnioConfig, o: &ConnectOptions) -> Result<Value> {
    if !o.server_vad
        || o.temperature.is_some()
        || [o.input_sample_rate, o.output_sample_rate]
            .iter()
            .any(|r| !matches!(r, 8000 | 16000 | 24000 | 44100 | 48000))
    {
        return Err(
            "Omnio requires automatic turns, PCM16 at a supported rate and no temperature".into(),
        );
    }
    let voice = o.voice.as_ref().unwrap_or(&config.voice);
    let mut req = json!({
        "type": "create",
        "model": config.model,
        "voice": voice,
        "instructions": o.system_prompt.as_deref().unwrap_or("You are a helpful voice assistant."),
        "input_audio_format": "pcm_s16le",
        "input_sample_rate": o.input_sample_rate,
        "input_num_channels": 1,
        "output_audio_format": "pcm_s16le",
        "output_sample_rate": o.output_sample_rate,
        "typing_enabled": true,
        "user_events_enabled": true,
        "system_events_enabled": true,
    });
    let fields = req.as_object_mut().ok_or("invalid create message")?;
    if let Some(opts) = &o.provider_config {
        for key in [
            "initial_state",
            "language_hints",
            "initial_language",
            "opening",
            "history",
        ] {
            if let Some(v) = opts.get(key) {
                fields.insert(key.into(), v.clone());
            }
        }
    }
    if let Some(tools) = &o.tools {
        let mut declarations = Vec::with_capacity(tools.len());
        for tool in tools {
            let name = tool["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("expected function name")?;
            if tool.get("type").is_some_and(|kind| kind != "function")
                || name.to_ascii_lowercase().starts_with("snx_")
            {
                return Err("Omnio requires client functions without the snx_ prefix".into());
            }
            declarations.push(json!({
                "type": "function",
                "name": name,
                "description": tool["description"].as_str().unwrap_or_default(),
                "parameters": roomkit_ai::declared_parameters(tool.get("parameters")),
            }));
        }
        fields.insert("tools".into(), Value::Array(declarations));
    }
    Ok(req)
}
pub(super) async fn open(
    config: SonioxOmnioConfig,
    req: Value,
) -> Result<(Socket, Option<String>)> {
    let mut ws = dial(
        &config.base_url,
        "authorization",
        &format!("Bearer {}", config.key),
        "Soniox",
    )
    .await?;
    send(&mut ws, &req).await?;
    while let Some(frame) = ws.try_next().await? {
        if let Message::Text(raw) = frame {
            let v: Value = serde_json::from_str(&raw)?;
            if v["type"] != "interaction_ready"
                || v["input_format"] != "pcm_s16le"
                || v["output_format"] != "pcm_s16le"
                || v["input_num_channels"] != 1
                || v["input_sample_rate"] != req["input_sample_rate"]
                || v["output_sample_rate"] != req["output_sample_rate"]
            {
                return Err(
                    "Omnio rejected the interaction or negotiated incompatible audio".into(),
                );
            }
            let id = field(&v, "interaction_id")?;
            return Ok((ws, Some(id)));
        }
    }
    Err("Omnio closed during setup".into())
}
fn field(v: &Value, key: &str) -> Result<String> {
    Ok(v[key].as_str().ok_or("invalid Omnio field")?.to_owned())
}
pub(super) enum Action {
    Audio(Bytes),
    Json(Value),
    Position,
}
// Estimate local playout from the PCM clock. Never report more samples than received.
struct Output {
    index: u64,
    played: Duration,
    available: Duration,
    since: Instant,
    due: Instant,
    ended: bool,
    cancelled: bool,
    transcript: Option<String>,
}
impl Output {
    fn advance(&mut self, now: Instant) {
        self.played = (self.played + now.saturating_duration_since(self.since)).min(self.available);
        self.since = now;
    }
}
pub(super) struct Turn {
    active: Arc<AtomicBool>,
    rate: u32,
    outputs: VecDeque<Output>,
    calls: HashSet<String>,
    delivered: Vec<Event>,
    ended: bool,
}
impl Turn {
    pub(super) fn new(active: Arc<AtomicBool>, rate: u32) -> Self {
        Self {
            active,
            rate,
            outputs: VecDeque::new(),
            calls: HashSet::new(),
            delivered: vec![],
            ended: false,
        }
    }
    fn output(&mut self, v: &Value) -> Result<&mut Output> {
        self.outputs
            .iter_mut()
            .find(|o| Some(o.index) == v["output_index"].as_u64())
            .ok_or_else(|| "unknown Omnio output".into())
    }
    fn report(&mut self, now: Instant) -> Option<Value> {
        let o = self.outputs.front_mut()?;
        if !o.cancelled {
            o.advance(now);
        }
        let done = o.cancelled || (o.ended && o.played == o.available);
        let msg = json!({"type":"position","output_index":o.index,"played_s":o.played.as_secs_f64(),"done":done});
        o.due = now + Duration::from_millis(250);
        if done {
            if !o.cancelled {
                if let Some(text) = o.transcript.take() {
                    self.delivered
                        .push(Event::Transcript(Assistant, text, true));
                }
                if self.outputs.len() == 1 {
                    self.delivered.push(Event::Boundary(Assistant, false));
                }
            }
            self.outputs.pop_front();
            self.active
                .store(self.outputs.iter().any(|o| !o.cancelled), Ordering::Release);
            if let Some(next) = self.outputs.front_mut() {
                next.since = now;
            }
        }
        Some(msg)
    }
    #[expect(
        clippy::too_many_lines,
        reason = "the wire event table keeps output and tool transitions together"
    )]
    fn event(&mut self, v: &Value) -> Result<Vec<Event>> {
        let now = Instant::now();
        let event = match v["type"].as_str() {
            Some("interaction_ended") => {
                self.ended = true;
                return Ok(vec![]);
            }
            Some(
                "error" | "event_rejected" | "state_rejected" | "message_rejected"
                | "user_text_rejected",
            ) => Event::Error(
                "omnio_rejected".into(),
                "Omnio rejected an interaction message".into(),
            ),
            Some("user_hearing") => {
                let text = format!(
                    "{}{}",
                    v["final"].as_str().unwrap_or_default(),
                    v["nonfinal"].as_str().unwrap_or_default()
                );
                Event::InputPreview(text)
            }
            Some("user_input") => Event::Transcript(User, field(v, "text")?, true),
            Some("agent_output_start") => {
                if self.outputs.len() >= 64 {
                    return Err("Omnio playback backlog exceeded".into());
                }
                let index = v["output_index"].as_u64().ok_or("missing output index")?;
                self.outputs.push_back(Output {
                    index,
                    played: Duration::ZERO,
                    available: Duration::ZERO,
                    since: now,
                    due: now + Duration::from_millis(250),
                    ended: false,
                    cancelled: false,
                    transcript: None,
                });
                if self.active.swap(true, Ordering::AcqRel) {
                    return Ok(vec![]);
                }
                Event::Boundary(Assistant, true)
            }
            Some("agent_output_audio") => {
                let pcm = STANDARD.decode(v["audio"].as_str().ok_or("missing audio")?)?;
                if !pcm.len().is_multiple_of(2) {
                    return Err("incomplete PCM16 sample".into());
                }
                let duration = Duration::from_secs_f64(
                    f64::from(u32::try_from(pcm.len() / 2)?) / f64::from(self.rate),
                );
                let first = self.outputs.len() == 1;
                let o = self.output(v)?;
                if first {
                    o.advance(now);
                }
                o.available += duration;
                Event::Audio(pcm.into())
            }
            Some("agent_output_text") => Event::Transcript(Assistant, field(v, "text")?, false),
            Some("agent_output_text_end") => {
                self.output(v)?.transcript = Some(field(v, "text")?);
                return Ok(vec![]);
            }
            Some("agent_output_end") => {
                let o = self.output(v)?;
                o.ended = true;
                o.due = now;
                return Ok(vec![]);
            }
            Some("agent_output_cancel") => {
                let first = self
                    .outputs
                    .front()
                    .is_some_and(|o| Some(o.index) == v["output_index"].as_u64());
                let Ok(o) = self.output(v) else {
                    return Ok(vec![]);
                };
                if first {
                    o.advance(now);
                }
                o.cancelled = true;
                o.due = now;

                let mut out = vec![Event::Boundary(User, true)];
                if self.outputs.iter().all(|o| o.cancelled) {
                    self.active.store(false, Ordering::Release);
                    out.push(Event::Boundary(Assistant, false));
                }
                out.push(Event::Boundary(User, false));
                return Ok(out);
            }
            Some("agent_output_heard") => Event::Transcript(Assistant, field(v, "text")?, true),
            Some("tool_call") => {
                let id = field(v, "call_id")?;
                if id.is_empty() || !self.calls.insert(id.clone()) {
                    return Err("invalid Omnio call ID".into());
                }
                Event::Tool(id, field(v, "name")?, function_arguments(v))
            }
            Some("tool_cancel") => {
                let id = field(v, "call_id")?;
                if !self.calls.remove(&id) {
                    return Ok(vec![]);
                }
                Event::Cancelled(vec![id])
            }
            _ => return Ok(vec![]),
        };
        Ok(vec![event])
    }
}
impl Protocol for Turn {
    type Action = Action;
    async fn background(&mut self) -> Vec<Event> {
        if self.delivered.is_empty() {
            std::future::pending().await
        } else {
            std::mem::take(&mut self.delivered)
        }
    }
    fn leaving(&self) -> bool {
        self.ended
    }
    fn scheduled(&self) -> Option<(Instant, Action)> {
        self.outputs.front().map(|o| (o.due, Action::Position))
    }
    fn cut(&mut self) -> Vec<Event> {
        self.active.store(false, Ordering::Release);
        if self.calls.is_empty() {
            vec![]
        } else {
            vec![Event::Cancelled(self.calls.drain().collect())]
        }
    }
    fn receive(&mut self, _: &VoiceSession, msg: Message) -> Result<Vec<Event>> {
        let Message::Text(raw) = msg else {
            return Ok(vec![]);
        };
        self.event(&serde_json::from_str(&raw)?)
    }
    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        match action {
            Action::Audio(bytes) => {
                tokio::time::timeout(Duration::from_secs(10), socket.send(Message::Binary(bytes)))
                    .await??;
            }
            Action::Json(v) => {
                if v["type"] == "tool_result"
                    && !self.calls.remove(v["call_id"].as_str().unwrap_or_default())
                {
                    return Ok(());
                }
                send(socket, &v).await?;
            }
            Action::Position => {
                if let Some(report) = self.report(Instant::now()) {
                    send(socket, &report).await?;
                }
            }
        }
        Ok(())
    }
    async fn finish(&mut self, socket: &mut Socket, _: &VoiceSession) -> Vec<Event> {
        let _sent = send(socket, &json!({"type":"stop"})).await;
        self.cut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SonioxOmnioProvider;
    use roomkit::{
        model::{ChannelId, ParticipantId, RoomId},
        voice::VoiceSessionOptions,
    };
    use roomkit_realtime::{InjectTextOptions, RealtimeVoiceProvider};
    use tokio::net::TcpListener;
    use tokio_tungstenite::{WebSocketStream, accept_async};
    type Peer = WebSocketStream<tokio::net::TcpStream>;
    async fn next(peer: &mut Peer) -> Value {
        let frame = peer.try_next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }
    #[test]
    fn back_to_back_outputs_share_a_playback_boundary() {
        let mut turn = Turn::new(Arc::default(), 24000);
        for index in [0, 1] {
            let opened = turn
                .event(&json!({"type":"agent_output_start", "output_index":index}))
                .unwrap();
            assert_eq!(opened.len(), usize::from(index == 0));
            turn.event(&json!({"type":"agent_output_end", "output_index":index}))
                .unwrap();
        }
        assert_eq!(turn.report(Instant::now()).unwrap()["output_index"], 0);
        assert!(turn.active.load(Ordering::Acquire) && turn.delivered.is_empty());
        assert_eq!(turn.report(Instant::now()).unwrap()["output_index"], 1);
        assert!(!turn.active.load(Ordering::Acquire));
        assert!(matches!(
            turn.delivered.as_slice(),
            [Event::Boundary(Assistant, false)]
        ));
    }

    #[test]
    fn interruption_commits_only_heard_text() {
        let mut turn = Turn::new(Arc::default(), 24000);
        for kind in [
            "agent_output_start",
            "agent_output_text_end",
            "agent_output_end",
            "agent_output_cancel",
        ] {
            let items = turn
                .event(&json!({"type":kind,"output_index":2,"text":"unheard"}))
                .unwrap();
            assert!(
                !items
                    .iter()
                    .any(|e| matches!(e, Event::Transcript(_, _, true)))
            );
        }
        let pos = turn.report(Instant::now()).unwrap();
        assert_eq!(pos["done"], true);
        assert!(turn.report(Instant::now()).is_none() && turn.delivered.is_empty());
        let heard = turn
            .event(&json!({"type":"agent_output_heard","text":"first"}))
            .unwrap();
        assert!(matches!(&heard[..],[Event::Transcript(Assistant,s,true)] if s=="first"));
    }
    #[tokio::test]
    async fn interaction_on_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = SonioxOmnioConfig::new("local-key");
        config.base_url = format!("ws://{}/", listener.local_addr().unwrap());
        let p = SonioxOmnioProvider::new(config).unwrap();
        let session = Arc::new(VoiceSession::new(
            "call".into(),
            RoomId::new("room").unwrap(),
            ParticipantId::new("user").unwrap(),
            ChannelId::new("voice").unwrap(),
            VoiceSessionOptions::default(),
        ));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut ws = accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            let create = next(&mut ws).await;
            assert_eq!(create["model"], "omnio-v1");
            assert_eq!(create["typing_enabled"], true);
            for event in [
                json!({"type":"interaction_ready","interaction_id":"xyz","input_num_channels":1,"input_format":"pcm_s16le","input_sample_rate":16000,"output_format":"pcm_s16le","output_sample_rate":24000}),
                json!({"type":"tool_call","name":"lookup","call_id":"tool1","arguments":"{}"}),
            ] {
                ws.send(Message::text(event.to_string())).await.unwrap();
            }
            assert!(ws.try_next().await.unwrap().unwrap().is_binary());
            for kind in ["user_text", "state", "event", "tool_result"] {
                assert_eq!(next(&mut ws).await["type"], kind);
            }
            for kind in [
                "agent_output_start",
                "agent_output_audio",
                "agent_output_end",
            ] {
                ws.send(Message::text(
                    json!({"type":kind,"output_index":0,"audio":"AQA="}).to_string(),
                ))
                .await
                .unwrap();
            }
            loop {
                let position = next(&mut ws).await;
                assert_eq!(position["type"], "position");
                if position["done"] == true {
                    break;
                }
            }
            tx.send(()).unwrap();
            assert_eq!(next(&mut ws).await["type"], "stop");
        });
        let (sent, mut calls) = tokio::sync::mpsc::unbounded_channel();
        p.on_tool_call(Arc::new(move |_, id, _, _| {
            sent.send(id).unwrap();
            Box::pin(async { Ok(()) })
        }));
        let opts = ConnectOptions {
            tools: Some(vec![json!({"name":"lookup"})]),
            ..Default::default()
        };
        p.connect(Arc::clone(&session), &opts).await.unwrap();
        p.send_audio(&session, vec![0; 640].into()).await.unwrap();
        p.inject_text(&session, "Bonjour", &InjectTextOptions::default())
            .await
            .unwrap();
        p.set_state(&session, "screen", Some("cart")).await.unwrap();
        p.user_event(&session, "click").await.unwrap();
        let id = calls.recv().await.unwrap();
        p.submit_tool_result(&session, &id, "done").await.unwrap();
        tokio::time::timeout(Duration::from_secs(4), rx)
            .await
            .unwrap()
            .unwrap();
        p.disconnect(&session).await.unwrap();
        server.await.unwrap();
    }
}
