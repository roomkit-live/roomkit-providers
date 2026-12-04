//! Use one room for the conversation so the assistant sees previous turns.
use super::{
    decisions::Decisions,
    output::{Text, VoiceOutput},
    timing::ReplyTiming,
};
use roomkit::voice::{VoiceSession, VoiceSessionOptions};
use roomkit::{
    AttachChannelOptions, ChannelError, CommitEventOptions, CreateRoomOptions, DeliveryHandle,
    InboundResult, ProcessInboundOptions, RoomKit,
    model::{
        ChannelId, ChannelType, EventContent, EventSource, EventStatus, InboundMessage,
        ParticipantId, RoomEvent, RoomId, TextContent, Visibility,
    },
};
use roomkit_ai::{AiChannel, AiChannelOptions, AiProvider, SpeakPolicy};
use std::sync::Arc;

pub(super) struct VoiceTurn {
    pub handle: DeliveryHandle,
    pub text: Text<'static>,
    pub timing: Arc<ReplyTiming>,
}

pub(super) struct Conversation {
    kit: RoomKit,
    room: RoomId,
    input: ChannelId,
    assistant: ChannelId,
    output: VoiceOutput,
    decisions: Option<Decisions>,
}

impl Conversation {
    pub(super) async fn open(
        provider: impl AiProvider + 'static,
        speak_policy: Option<Arc<dyn SpeakPolicy>>,
    ) -> Result<Self, ChannelError> {
        let kit = RoomKit::new(roomkit::RoomKitOptions::default());
        let input = ChannelId::new("transcript")?;
        let assistant = ChannelId::new("claude")?;
        let decisions = speak_policy
            .as_ref()
            .map(|_| Decisions::observe(&kit, &assistant))
            .transpose()?;
        let agent = AiChannel::new(assistant.clone(), provider, AiChannelOptions {
            speak_policy,
            reasoning_effort: Some(super::REASONING_EFFORT.into()),
            system_prompt: Some("You are a voice assistant. Reply in the user's language, in one or two short sentences suitable for speaking aloud.".into()),
            ..Default::default()
        })?;
        let output = VoiceOutput::new(input.clone());
        kit.register_channel(output.clone())?;
        kit.register_channel(agent)?;
        let room = RoomId::new("local-voice")?;
        kit.create_room(CreateRoomOptions {
            room_id: Some(room.clone()),
            ..Default::default()
        })
        .await?;
        for channel in [&input, &assistant] {
            kit.attach_channel(&room, channel, AttachChannelOptions::default())
                .await?;
        }
        Ok(Self {
            kit,
            room,
            input,
            assistant,
            output,
            decisions,
        })
    }

    pub(super) fn has_speak_policy(&self) -> bool {
        self.decisions.is_some()
    }

    pub(super) fn session(&self) -> Result<Arc<VoiceSession>, ChannelError> {
        Ok(Arc::new(VoiceSession::new(
            "local".into(),
            self.room.clone(),
            ParticipantId::new("speaker")?,
            self.input.clone(),
            VoiceSessionOptions::default(),
        )))
    }

    pub(super) async fn superseded(&self, answer: &RoomEvent) -> Result<(), ChannelError> {
        let mut metadata = answer.metadata.clone();
        metadata.insert("cancellation_reason".into(), roomkit::SUPERSEDED.into());
        self.kit
            .update_event(
                &self.room,
                &answer.id,
                roomkit::UpdateEventOptions {
                    metadata: Some(metadata),
                    ..Default::default()
                },
            )
            .await?
            .ok_or("the superseded answer was not in the room")?;
        Ok(())
    }

    pub(super) async fn interrupted(
        &self,
        answer: &RoomEvent,
        played_ms: u64,
        percentage: Option<f64>,
        session: &VoiceSession,
    ) -> Result<(), ChannelError> {
        let mut record = RoomEvent::new(
            self.room.clone(),
            EventSource::new(self.input.clone(), ChannelType::VOICE),
            answer.content.clone(),
        );
        record.visibility = Visibility::Internal;
        record.status = EventStatus::Delivered;
        record.metadata = serde_json::from_value(serde_json::json!({
            "interrupted": true, "played_ms": played_ms, "voice_session_id": session.id,
            "answer_channel_id": answer.source.channel_id, "answer_responds_to": answer.responds_to
        }))?;
        if let Some(share) = percentage {
            record
                .metadata
                .insert("played_percentage".into(), share.into());
        }
        self.kit
            .commit_event(&self.room, record, CommitEventOptions::default())
            .await?;
        Ok(())
    }

    pub(super) async fn start(
        &self,
        text: String,
        timing: Arc<ReplyTiming>,
    ) -> Result<VoiceTurn, ChannelError> {
        let pieces = self.output.listen(Arc::clone(&timing));
        let message = InboundMessage::new(self.input.clone(), "speaker", TextContent::new(text));
        let result = self
            .kit
            .process_inbound(
                message,
                ProcessInboundOptions {
                    room_id: Some(self.room.clone()),
                    defer_delivery: true,
                    ..Default::default()
                },
            )
            .await?;
        if let Some(error) = result.error {
            return Err(error.message.into());
        }
        Ok(VoiceTurn {
            handle: result.delivery.ok_or("voice turn has no delivery")?,
            text: pieces,
            timing,
        })
    }

    pub(super) async fn answer(
        &self,
        handle: &DeliveryHandle,
    ) -> Result<Option<RoomEvent>, ChannelError> {
        let result = handle.wait().await;
        self.output.finish();
        let result = result?;
        let silent = result.event.as_ref().is_some_and(|event| {
            self.decisions
                .as_ref()
                .is_some_and(|d| d.is_silent(&event.id))
        });
        let answer = self.spoken(result)?;
        if answer.is_none() && !silent {
            return Err("the assistant returned no spoken answer".into());
        }
        Ok(answer)
    }

    pub(super) fn spoken(&self, result: InboundResult) -> Result<Option<RoomEvent>, ChannelError> {
        if let Some(error) = result.error {
            return Err(error.message.into());
        }
        Ok(result.response_events.into_iter().filter(|event| event.source.channel_id == self.assistant)
            .find(|event| matches!(&event.content, EventContent::Text(t) if !t.body.trim().is_empty())))
    }

    #[cfg(test)]
    async fn reply(&self, text: String) -> Result<RoomEvent, ChannelError> {
        use futures_util::TryStreamExt;
        let VoiceTurn { handle, text, .. } = self.start(text, Arc::new(ReplyTiming::new())).await?;
        let (answer, _) = tokio::try_join!(self.answer(&handle), text.try_collect::<Vec<_>>())?;
        answer.ok_or_else(|| "expected a spoken reply".into())
    }

    pub(super) async fn close(self) -> Result<(), ChannelError> {
        self.kit.close().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{AiRole, MockAiProvider, MockAiProviderOptions};

    #[tokio::test]
    async fn interrupting_records_the_audio_heard_and_marks_the_next_model_turn()
    -> Result<(), ChannelError> {
        let mock = MockAiProvider::new(MockAiProviderOptions {
            responses: vec!["One two three four five six.".into(), "Hello.".into()],
            ..Default::default()
        });
        let room = Conversation::open(mock.clone(), None).await?;
        let session = room.session()?;
        let first = room.reply("Count aloud".into()).await?;
        room.interrupted(&first, 1200, None, &session).await?;
        room.reply("Wait, say hello".into()).await?;
        let calls = mock.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].messages.iter().any(|m| {
            m.role == AiRole::Assistant
                && m.text()
                    .contains("The person cut you off during this answer, 1.2 s in")
        }));
        assert!(
            calls[1]
                .messages
                .iter()
                .any(|m| m.role == AiRole::User
                    && m.text().contains("Cut answers, from the runtime"))
        );
        room.close().await
    }

    #[tokio::test]
    async fn an_unplayed_answer_is_superseded_in_the_next_model_turn() -> Result<(), ChannelError> {
        let mock = MockAiProvider::new(MockAiProviderOptions {
            responses: vec!["Unheard reply.".into(), "Hello.".into()],
            ..Default::default()
        });
        let room = Conversation::open(mock.clone(), None).await?;
        let answer = room.reply("Count".into()).await?;
        room.superseded(&answer).await?;
        room.reply("Say hello".into()).await?;
        let calls = mock.calls();
        assert_eq!(calls.len(), 2);
        assert!(
            calls[1]
                .messages
                .iter()
                .all(|m| !m.text().contains("Unheard reply.")
                    && !m.text().contains("The person cut you off"))
        );
        room.close().await
    }

    #[tokio::test]
    async fn the_next_spoken_turn_uses_the_same_rooms_history() -> Result<(), ChannelError> {
        let mock = MockAiProvider::new(MockAiProviderOptions {
            responses: vec!["Hello Ada.".into(), "Your name is Ada.".into()],
            ..Default::default()
        });
        let room = Conversation::open(mock.clone(), None).await?;
        assert_eq!(
            room.reply("My name is Ada.".into()).await?.content,
            EventContent::Text(TextContent::new("Hello Ada."))
        );
        assert_eq!(
            room.reply("What is my name?".into()).await?.content,
            EventContent::Text(TextContent::new("Your name is Ada."))
        );
        let calls = mock.calls();
        let messages = &calls.last().ok_or("missing model call")?.messages;
        assert!(
            messages
                .iter()
                .any(|m| m.role == AiRole::User && m.text().contains("My name is Ada."))
        );
        assert!(
            messages
                .iter()
                .any(|m| m.role == AiRole::Assistant && m.text().contains("Hello Ada."))
        );
        room.close().await
    }
}
