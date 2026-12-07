//! A call opened by a wake word and closed when the caller is done.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, HookExecution, HookOptions, HookTrigger,
    RoomKit, RoomKitOptions,
    model::{ChannelId, Metadata, ParticipantId, RoomContext, RoomId},
    voice::{PartialTranscriptionEvent, SpeechBoundary, VoiceBackend, WakeWord},
};
use roomkit_ai::{ToolError, ToolHandler, ToolResult, compose_tool_handlers};
use roomkit_realtime::{
    RealtimeDelegationEvent, RealtimeTranscriptionEvent, RealtimeVoiceChannel,
    RealtimeVoiceChannelOptions, RealtimeVoiceProvider, StartSessionOptions, TranscriptionRole,
    WaitIdleOptions,
};
use serde_json::{Value, json};
use std::{fmt, sync::Arc, time::Duration};
use tokio::{sync::watch, time::Instant};

pub(super) const HANG_UP: &str = "hang_up";
/// Time for the model to begin its goodbye after it asked to hang up.
const GOODBYE: Duration = Duration::from_secs(2);
/// Time for it to end.
const GOODBYE_LIMIT: Duration = Duration::from_secs(4);
/// What the assistant is told, and what it can do beside hanging up.
/// By default it only talks, for as long as the caller likes.
#[derive(Default)]
pub(super) struct Role {
    pub(super) prompt: String,
    pub(super) tools: Vec<Value>,
    pub(super) tool_handler: Option<ToolHandler>,
    /// The tools that complete a request: the call ends once one has succeeded.
    pub(super) completing: &'static [&'static str],
    /// The longest a call may last, whoever is still heard.
    pub(super) limit: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    HungUp,
    Done,
    Quiet,
    TooLong,
    Disconnected,
}
impl fmt::Display for Ending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::HungUp => "The assistant hung up.",
            Self::Done => "The request is done. Call ended.",
            Self::TooLong => "The call reached its limit. Call ended.",
            Self::Quiet => "Nobody spoke for a while. Call ended.",
            Self::Disconnected => "The call was disconnected.",
        })
    }
}

pub(super) struct Assistant {
    kit: RoomKit,
    channel: RealtimeVoiceChannel,
    room: RoomId,
    last_words: watch::Sender<Instant>,
    /// Why the call should end, once something said so.
    over: watch::Sender<Option<Ending>>,
    limit: Option<Duration>,
}

impl Assistant {
    pub(super) async fn new(
        provider: Arc<dyn RealtimeVoiceProvider>,
        transport: Arc<dyn VoiceBackend>,
        voice: RealtimeVoiceChannelOptions,
        role: Role,
    ) -> Result<Self, ChannelError> {
        let over = watch::Sender::new(None);
        let mut tools = role.tools;
        tools.push(hang_up_definition());
        let mut tool_handler = hang_up_handler(over.clone());
        if let Some(handler) = role.tool_handler {
            let handler = completing_handler(handler, role.completing, over.clone());
            tool_handler = compose_tool_handlers(vec![tool_handler, handler])?;
        }
        let kit = RoomKit::new(RoomKitOptions::default());
        let id = ChannelId::new("voice")?;
        let options = RealtimeVoiceChannelOptions {
            system_prompt: Some(role.prompt),
            tools: Some(tools),
            tool_handler: Some(tool_handler),
            ..voice
        };
        let channel = RealtimeVoiceChannel::new(id.clone(), provider, transport, options)?;
        kit.register_channel(channel.clone())?;
        let last_words = watch::Sender::new(Instant::now());
        follow(&kit, &last_words)?;
        let room = kit.create_room(CreateRoomOptions::default()).await?.id;
        kit.attach_channel(&room, &id, AttachChannelOptions::default())
            .await?;
        Ok(Self {
            kit,
            channel,
            room,
            last_words,
            over,
            limit: role.limit,
        })
    }

    /// Open a session that replays the microphone from the wake word, and stay
    /// until the model hangs up, the request is done or both sides have been quiet.
    pub(super) async fn converse(
        &self,
        wake: &WakeWord,
        quiet: Duration,
    ) -> Result<Ending, ChannelError> {
        self.over.send_replace(None);
        let session = self
            .channel
            .start_session(
                self.room.clone(),
                ParticipantId::new("local-user")?,
                Arc::new(()),
                StartSessionOptions {
                    metadata: wake.session_metadata(),
                    ..Default::default()
                },
            )
            .await?;
        self.last_words.send_replace(Instant::now());
        let ending = tokio::select! {
            ending = self.over() => ending,
            () = self.quiet_for(quiet) => Ending::Quiet,
            () = limit(self.limit) => Ending::TooLong,
            () = super::headset::disconnected(&session) => Ending::Disconnected,
        };
        self.channel.end_session(&session).await;
        Ok(ending)
    }

    /// Wait for a reason to end the call, then for the end of what is being said
    /// and done. Work that continues meanwhile postpones the end.
    async fn over(&self) -> Ending {
        let mut over = self.over.subscribe();
        loop {
            let ending = over.wait_for(Option::is_some).await.ok().and_then(|e| *e);
            let Some(ending) = ending else {
                return std::future::pending().await;
            };
            tokio::time::sleep(GOODBYE).await;
            // A model that said goodbye before it called the tool adds nothing.
            self.idle_within(GOODBYE_LIMIT).await;
            if !over.has_changed().unwrap_or(false) {
                return ending;
            }
        }
    }

    /// Wait until nobody has spoken, and no tool has run, for this long.
    async fn quiet_for(&self, quiet: Duration) {
        loop {
            let last = *self.last_words.borrow();
            tokio::time::sleep_until(last + quiet).await;
            if *self.last_words.borrow() != last {
                continue;
            }
            if self.idle_within(Duration::ZERO).await {
                return;
            }
            // Still speaking or working. The silence starts when that is over.
            self.idle_within(Duration::from_mins(1)).await;
            self.last_words.send_replace(Instant::now());
        }
    }

    async fn idle_within(&self, timeout: Duration) -> bool {
        let options = WaitIdleOptions {
            timeout,
            ..Default::default()
        };
        self.channel.wait_idle(&self.room, &options).await.is_ok()
    }

    /// Read the open sessions, to play the other side of a call.
    #[cfg(test)]
    pub(super) fn sessions(&self) -> impl Fn() -> Vec<Arc<roomkit::voice::VoiceSession>> + use<> {
        let (channel, room) = (self.channel.clone(), self.room.clone());
        move || channel.get_room_sessions(&room)
    }

    pub(super) async fn close(self) -> Result<(), ChannelError> {
        self.channel.close().await;
        Ok(self.kit.close().await?)
    }
}

/// Note when anyone speaks, and print what each side said.
fn follow(kit: &RoomKit, last_words: &watch::Sender<Instant>) -> Result<(), ChannelError> {
    let hook = HookOptions {
        execution: HookExecution::Async,
        ..Default::default()
    };
    let heard = last_words.clone();
    kit.hook(
        HookTrigger::OnSpeechStart,
        move |_: SpeechBoundary<true>, _: RoomContext| {
            heard.send_replace(Instant::now());
            async {}
        },
        hook.clone(),
    )?;
    let heard = last_words.clone();
    kit.hook(
        HookTrigger::OnPartialTranscription,
        move |_: PartialTranscriptionEvent, _: RoomContext| {
            heard.send_replace(Instant::now());
            async {}
        },
        hook.clone(),
    )?;
    kit.hook(
        HookTrigger::OnRealtimeDelegation,
        move |_: RealtimeDelegationEvent, _: RoomContext| {
            println!("(work delegated to the backend)");
            async {}
        },
        hook.clone(),
    )?;
    kit.hook(
        HookTrigger::OnTranscription,
        move |event: RealtimeTranscriptionEvent, _: RoomContext| {
            let speaker = match event.role {
                TranscriptionRole::User => "You",
                TranscriptionRole::Assistant => "Assistant",
            };
            println!("{speaker}: {}", event.text);
            async {}
        },
        hook,
    )?;
    Ok(())
}

fn hang_up_definition() -> Value {
    json!({
        "name": HANG_UP,
        "description": "End the call once the user says they are done, says goodbye or asks to hang up.",
        "parameters": {"type": "object", "properties": {}, "additionalProperties": false}
    })
}

fn hang_up_handler(over: watch::Sender<Option<Ending>>) -> ToolHandler {
    ToolHandler::new(move |name: String, _: Metadata| {
        let over = over.clone();
        async move {
            if name != HANG_UP {
                return Err(ToolError::unserved(name));
            }
            println!("(hang_up called)");
            over.send_replace(Some(Ending::HungUp));
            Ok(ToolResult::Json(json!({"status": "hanging up"})))
        }
    })
}

/// Serve the role's tools, and end the call once one that completes a request succeeded.
fn completing_handler(
    handler: ToolHandler,
    completing: &'static [&'static str],
    over: watch::Sender<Option<Ending>>,
) -> ToolHandler {
    ToolHandler::new(move |name: String, arguments: Metadata| {
        println!("({name} {})", json!(arguments));
        let over = over.clone();
        // Still working: whoever waits to end the call waits again.
        over.send_if_modified(|ending| ending.is_some());
        let call = handler.call(name.clone(), arguments);
        async move {
            let result = call.await;
            match &result {
                Ok(_) if completing.contains(&name.as_str()) => {
                    over.send_replace(Some(Ending::Done));
                }
                Ok(_) => {}
                Err(error) => {
                    println!("({name} failed: {error})");
                    // The caller must hear what went wrong, and may answer.
                    over.send_if_modified(|ending| {
                        ending.take_if(|ending| *ending == Ending::Done).is_some()
                    });
                }
            }
            result
        }
    })
}

async fn limit(limit: Option<Duration>) {
    match limit {
        Some(limit) => tokio::time::sleep(limit).await,
        None => std::future::pending().await,
    }
}
