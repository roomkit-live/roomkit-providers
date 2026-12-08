//! A call opened by a wake word and closed when the caller is done.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, HookExecution, HookOptions, HookTrigger,
    RoomKit, RoomKitOptions,
    model::{ChannelId, Metadata, ParticipantId, RoomContext, RoomEvent, RoomId},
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
const GOODBYE: Duration = Duration::from_secs(1);
/// Time for it to end.
const GOODBYE_LIMIT: Duration = Duration::from_secs(4);
/// A call costs money. No misunderstanding keeps one open longer than this.
const LONGEST_CALL: Duration = Duration::from_mins(15);

/// What the assistant is told, and what it can do beside hanging up.
#[derive(Default)]
pub(super) struct Role {
    pub(super) prompt: String,
    pub(super) tools: Vec<Value>,
    pub(super) tool_handler: Option<ToolHandler>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    HungUp,
    Quiet,
    TooLong,
    Disconnected,
}
impl fmt::Display for Ending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::HungUp => "The assistant hung up.",
            Self::TooLong => "The call reached its limit. Call ended.",
            Self::Quiet => "Nobody spoke for a while. Call ended.",
            Self::Disconnected => "The call was disconnected.",
        })
    }
}

/// The last sign of a conversation.
#[derive(Clone, Copy)]
struct Activity {
    /// Someone spoke, or lyrics were taken for it.
    heard: Instant,
    /// The assistant spoke or worked: someone is talking to it.
    answered: Instant,
}
impl Activity {
    fn now() -> Self {
        let now = Instant::now();
        Self {
            heard: now,
            answered: now,
        }
    }
    /// When to stop waiting. Speech the assistant does not answer, as lyrics should be,
    /// only holds the call twice as long as silence.
    fn end(self, quiet: Duration) -> Instant {
        (self.heard + quiet).min(self.answered + quiet * 2)
    }
}

pub(super) struct Assistant {
    kit: RoomKit,
    channel: RealtimeVoiceChannel,
    room: RoomId,
    activity: watch::Sender<Activity>,
    /// How many tools are running.
    working: watch::Sender<usize>,
    hung_up: watch::Sender<bool>,
}

impl Assistant {
    pub(super) async fn new(
        provider: Arc<dyn RealtimeVoiceProvider>,
        transport: Arc<dyn VoiceBackend>,
        voice: RealtimeVoiceChannelOptions,
        role: Role,
    ) -> Result<Self, ChannelError> {
        let activity = watch::Sender::new(Activity::now());
        let working = watch::Sender::new(0);
        let hung_up = watch::Sender::new(false);
        let mut tools = role.tools;
        tools.push(hang_up_definition());
        let mut tool_handler = hang_up_handler(hung_up.clone());
        if let Some(handler) = role.tool_handler {
            let handler = followed_handler(handler, activity.clone(), working.clone());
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
        follow(&kit, &activity)?;
        let room = kit.create_room(CreateRoomOptions::default()).await?.id;
        kit.attach_channel(&room, &id, AttachChannelOptions::default())
            .await?;
        Ok(Self {
            kit,
            channel,
            room,
            activity,
            working,
            hung_up,
        })
    }

    /// Open a session that replays the microphone from the wake word, and stay
    /// until the model hangs up or nobody has talked to it for this long.
    pub(super) async fn converse(
        &self,
        wake: &WakeWord,
        quiet: Duration,
    ) -> Result<Ending, ChannelError> {
        self.hung_up.send_replace(false);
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
        self.activity.send_replace(Activity::now());
        let ending = tokio::select! {
            () = self.goodbye() => Ending::HungUp,
            () = self.quiet_for(quiet) => Ending::Quiet,
            () = tokio::time::sleep(LONGEST_CALL) => Ending::TooLong,
            () = super::headset::disconnected(&session) => Ending::Disconnected,
        };
        self.channel.end_session(&session).await;
        Ok(ending)
    }

    /// Wait for the model to hang up, then for the end of what it is saying,
    /// unless the caller speaks: an answer would only delay the end.
    async fn goodbye(&self) {
        let mut hung_up = self.hung_up.subscribe();
        if hung_up.wait_for(|hung_up| *hung_up).await.is_err() {
            return std::future::pending().await;
        }
        let asked = Instant::now();
        let mut activity = self.activity.subscribe();
        tokio::time::sleep(GOODBYE).await;
        tokio::select! {
            // A model that said goodbye before it called the tool adds nothing.
            _ = self.idle_within(GOODBYE_LIMIT) => {}
            _ = activity.wait_for(|last| last.heard > last.answered.max(asked)) => {}
        }
    }

    /// Wait until nobody has talked to the assistant for this long, and no tool is running.
    ///
    /// The transcripts tell, at the pace of the voices. `wait_idle` does not: a session
    /// is busy while lyrics play, and after a tool whose result the model does not comment.
    async fn quiet_for(&self, quiet: Duration) {
        let mut working = self.working.subscribe();
        loop {
            let end = self.activity.borrow().end(quiet);
            tokio::time::sleep_until(end).await;
            // A tool that ends is a new sign of activity.
            let _open = working.wait_for(|tools| *tools == 0).await;
            if self.activity.borrow().end(quiet) <= end {
                return;
            }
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
fn follow(kit: &RoomKit, activity: &watch::Sender<Activity>) -> Result<(), ChannelError> {
    let hook = HookOptions {
        execution: HookExecution::Async,
        ..Default::default()
    };
    let seen = activity.clone();
    kit.hook(
        HookTrigger::OnSpeechStart,
        move |_: SpeechBoundary<true>, _: RoomContext| {
            seen.send_modify(|activity| activity.heard = Instant::now());
            async {}
        },
        hook.clone(),
    )?;
    let seen = activity.clone();
    kit.hook(
        HookTrigger::OnPartialTranscription,
        move |event: PartialTranscriptionEvent, _: RoomContext| {
            if event.role == "user" {
                seen.send_modify(|activity| activity.heard = Instant::now());
            } else {
                seen.send_replace(Activity::now());
            }
            async {}
        },
        hook.clone(),
    )?;
    kit.hook(
        HookTrigger::OnError,
        |event: RoomEvent, _: RoomContext| {
            let detail = |key| event.metadata.get(key).and_then(Value::as_str);
            let (kind, error) = (detail("error_type"), detail("error"));
            println!(
                "(error {}: {})",
                kind.unwrap_or("unknown"),
                error.unwrap_or_default()
            );
            async {}
        },
        hook.clone(),
    )?;
    let seen = activity.clone();
    kit.hook(
        HookTrigger::OnRealtimeDelegation,
        move |_: RealtimeDelegationEvent, _: RoomContext| {
            println!("(work delegated to the backend)");
            seen.send_replace(Activity::now());
            async {}
        },
        hook.clone(),
    )?;
    let seen = activity.clone();
    kit.hook(
        HookTrigger::OnTranscription,
        move |event: RealtimeTranscriptionEvent, _: RoomContext| {
            let speaker = match event.role {
                TranscriptionRole::User => "You",
                TranscriptionRole::Assistant => {
                    seen.send_replace(Activity::now());
                    "Assistant"
                }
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

fn hang_up_handler(hung_up: watch::Sender<bool>) -> ToolHandler {
    ToolHandler::new(move |name: String, _: Metadata| {
        let hung_up = hung_up.clone();
        async move {
            if name != HANG_UP {
                return Err(ToolError::unserved(name));
            }
            println!("(hang_up called)");
            hung_up.send_replace(true);
            Ok(ToolResult::Json(json!({"status": "hanging up"})))
        }
    })
}

/// Serve the role's tools, print their use and count it as an answer.
fn followed_handler(
    handler: ToolHandler,
    activity: watch::Sender<Activity>,
    working: watch::Sender<usize>,
) -> ToolHandler {
    ToolHandler::new(move |name: String, arguments: Metadata| {
        println!("({name} {})", json!(arguments));
        let running = Running::new(activity.clone(), working.clone());
        let call = handler.call(name.clone(), arguments);
        async move {
            let _running = running;
            let result = call.await;
            if let Err(error) = &result {
                println!("({name} failed: {error})");
            }
            result
        }
    })
}

/// A tool at work, until it ends or is given up.
struct Running {
    activity: watch::Sender<Activity>,
    working: watch::Sender<usize>,
}
impl Running {
    fn new(activity: watch::Sender<Activity>, working: watch::Sender<usize>) -> Self {
        working.send_modify(|tools| *tools += 1);
        Self { activity, working }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.activity.send_replace(Activity::now());
        self.working.send_modify(|tools| *tools -= 1);
    }
}
