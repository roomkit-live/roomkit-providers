//! RoomKit's iMessage contract, RFC Appendix A.19.

use roomkit::ChannelError;
use roomkit::providers::imessage::IMessageProvider;
use roomkit_core::model::{ProviderResult, RoomEvent};

use super::{ChertIMessage, Line};

impl IMessageProvider for ChertIMessage {
    fn name(&self) -> &str {
        match &self.line {
            Line::Dedicated { .. } => "ChertIMessageProvider",
            Line::Shared { .. } => "ChertSharedIMessageProvider",
        }
    }

    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        Ok(Self::send(self, event, to).await)
    }

    fn verify_signature(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        Ok(Self::verify_signature(self, payload, signature))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::{
        ImessageChannelOptions, PostOptions, ProcessInboundOptions, RoomKit, RoomKitOptions,
        TransportProvider, imessage_channel,
    };
    use roomkit_core::model::{ChannelId, InboundMessage, TextContent};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn roomkit_replies_to_the_bound_chat_through_chert()
    -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut provider = ChertIMessage::dedicated("tenant", "example", None, 5.0, 2.0)
            .map_err(|_| "client setup")?;
        assert!(provider.point_at(listener.local_addr()?));
        assert_eq!(provider.name(), "ChertIMessageProvider");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await?;
            let mut request = Vec::new();
            let mut buffer = [0; 2048];
            while !request.windows(4).any(|b| b == b"\r\n\r\n") {
                let n = stream.read(&mut buffer).await?;
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..n]);
            }
            let body = r#"{"message":{"id":"sent-1","status":"sent"}}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await?;
            Ok::<_, std::io::Error>(request)
        });
        let kit = RoomKit::new(RoomKitOptions::default());
        let channel = ChannelId::new("apple")?;
        kit.register_channel(imessage_channel(
            channel.clone(),
            ImessageChannelOptions {
                provider: Some(TransportProvider::imessage(provider)),
            },
        ))?;
        let mut msg = InboundMessage::new(channel, "author@example.org", TextContent::new("Hello"));
        msg.metadata.insert("chat_id".into(), json!("chat-42"));
        let event = kit
            .process_inbound(msg, ProcessInboundOptions::default())
            .await?
            .event
            .ok_or("missing inbound event")?;
        kit.post(
            &event.room_id,
            TextContent::new("Answer"),
            PostOptions::default(),
        )
        .await?;
        kit.close().await?;
        let request = tokio::time::timeout(std::time::Duration::from_secs(5), server).await???;
        assert!(request.starts_with(b"POST /api/v1/chats/chat-42/messages HTTP/1.1"));
        Ok(())
    }
}
