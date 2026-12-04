//! Use one room for the conversation so the assistant sees previous turns.
use super::{
    assistant::Assistant,
    decisions::Decisions,
    models::Models,
    output::{Text, VoiceOutput},
    timing::ReplyTiming,
};
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, DeliveryHandle, InboundResult,
    ProcessInboundOptions, RoomKit,
    model::{ChannelId, ChannelType, EventContent, InboundMessage, RoomEvent, RoomId, TextContent},
};

use roomkit_ai::AiProvider;
use std::sync::Arc;

pub(super) struct VoiceTurn {
    pub handle: DeliveryHandle,
    pub text: Text<'static>,
}

pub(super) struct Conversation {
    kit: RoomKit,
    room: RoomId,
    input: ChannelId,
    assistant: ChannelId,
    output: VoiceOutput,
    decisions: Option<Decisions>,
    routed_models: Option<Models>,
}

impl Conversation {
    pub(super) async fn open(
        models: Assistant<impl AiProvider + 'static>,
        input_type: ChannelType,
    ) -> Result<Self, ChannelError> {
        let kit = RoomKit::new(roomkit::RoomKitOptions::default());
        let input = ChannelId::new("transcript")?;
        let assistant = ChannelId::new("claude")?;
        let output = VoiceOutput::new(input.clone(), input_type);
        kit.register_channel(output.clone())?;
        let (decisions, routed_models) = models.register(&kit, &assistant)?;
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
            routed_models,
        })
    }

    #[cfg(test)]
    pub(super) fn has_speak_policy(&self) -> bool {
        self.decisions.is_some()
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
        let result = self.kit.close().await;
        if let Some(models) = self.routed_models {
            models.close().await;
        }
        result?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{AiRole, MockAiProvider, MockAiProviderOptions};

    #[tokio::test]
    async fn the_next_spoken_turn_uses_the_same_rooms_history() -> Result<(), ChannelError> {
        let mock = MockAiProvider::new(MockAiProviderOptions {
            responses: vec!["Hello Ada.".into(), "Your name is Ada.".into()],
            ..Default::default()
        });
        let room =
            Conversation::open(Assistant::Fixed(mock.clone(), None), ChannelType::VOICE).await?;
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
