//! Match a room's authoritative transcript before continuing a native chat session.
use uzu::types::session::chat::{ChatContentBlock, ChatMessage, ChatRole};

pub(super) fn extends(request: &[ChatMessage], history: &[ChatMessage]) -> bool {
    !history.is_empty()
        && request.len() > history.len()
        && history.iter().zip(request).all(|(stored, sent)| {
            // As in Uzu's chat server, an echoed assistant reply may omit the
            // model's own reasoning. Explicit reasoning and tool calls still match exactly.
            let omit_reasoning =
                sent.role == ChatRole::Assistant {} && !sent.content.iter().any(is_reasoning);
            stored.role == sent.role
                && stored.metadata == sent.metadata
                && stored
                    .content
                    .iter()
                    .filter(|b| !(omit_reasoning && is_reasoning(b)))
                    .eq(&sent.content)
        })
}

fn is_reasoning(block: &ChatContentBlock) -> bool {
    matches!(block, ChatContentBlock::Reasoning { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_omitted_assistant_reasoning_may_differ_on_a_continuation() {
        let q = ChatMessage::user().with_text("How many?".into());
        let plain = ChatMessage::assistant().with_text("Two".into());
        let reply = ChatMessage::assistant()
            .with_reasoning("Count.".into())
            .with_text("Two".into());
        let history = [q.clone(), reply.clone()];
        assert!(extends(&[q.clone(), plain, q.clone()], &history));
        assert!(extends(&[q.clone(), reply.clone(), q.clone()], &history));
        assert!(!extends(&history, &history));
        for changed in [
            ChatMessage::assistant().with_text("Three".into()),
            ChatMessage::assistant()
                .with_reasoning("Changed".into())
                .with_text("Two".into()),
            ChatMessage::user().with_text("Two".into()),
        ] {
            assert!(!extends(&[q.clone(), changed, q.clone()], &history));
        }
        assert!(!extends(
            &[ChatMessage::user().with_text("Edited".into()), reply, q],
            &history
        ));
    }
}
