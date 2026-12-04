//! Use one room for the conversation so the assistant sees previous turns.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, ProcessInboundOptions, RoomKit,
    TransportChannel, TransportChannelOptions,
    model::{ChannelId, ChannelType, EventContent, InboundMessage, RoomId, TextContent},
};
use roomkit_ai::{AiChannel, AiChannelOptions, AiProvider};

pub(super) struct Conversation {
    kit: RoomKit,
    room: RoomId,
    input: ChannelId,
    assistant: ChannelId,
}

impl Conversation {
    pub(super) async fn open(provider: impl AiProvider + 'static) -> Result<Self, ChannelError> {
        let kit = RoomKit::new(roomkit::RoomKitOptions::default());
        let input = ChannelId::new("transcript")?;
        let assistant = ChannelId::new("claude")?;
        let agent = AiChannel::new(assistant.clone(), provider, AiChannelOptions {
            system_prompt: Some("You are a voice assistant. Reply in the user's language, in one or two short sentences suitable for speaking aloud.".into()),
            ..Default::default()
        })?;
        kit.register_channel(TransportChannel::new(
            input.clone(),
            ChannelType::CLI,
            TransportChannelOptions::default(),
        ))?;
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
        })
    }

    pub(super) async fn reply(&self, text: String) -> Result<String, ChannelError> {
        let message = InboundMessage::new(self.input.clone(), "speaker", TextContent::new(text));
        let result = self
            .kit
            .process_inbound(
                message,
                ProcessInboundOptions {
                    room_id: Some(self.room.clone()),
                    ..Default::default()
                },
            )
            .await?;
        if let Some(error) = result.error {
            return Err(error.message.into());
        }
        result
            .response_events
            .into_iter()
            .filter(|event| event.source.channel_id == self.assistant)
            .filter_map(|event| {
                if let EventContent::Text(text) = event.content {
                    Some(text.body)
                } else {
                    None
                }
            })
            .find(|text| !text.trim().is_empty())
            .ok_or_else(|| "the assistant returned no spoken answer".into())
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
    async fn the_next_spoken_turn_uses_the_same_rooms_history() -> Result<(), ChannelError> {
        let mock = MockAiProvider::new(MockAiProviderOptions {
            responses: vec!["Hello Ada.".into(), "Your name is Ada.".into()],
            ..Default::default()
        });
        let room = Conversation::open(mock.clone()).await?;
        assert_eq!(room.reply("My name is Ada.".into()).await?, "Hello Ada.");
        assert_eq!(
            room.reply("What is my name?".into()).await?,
            "Your name is Ada."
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
