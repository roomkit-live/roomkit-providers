//! Keep the playback explanation out of the caller's words for the local voice model.
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{ChannelId, HookResult, RoomContext, hook::AllowOptions},
};
use roomkit_ai::{
    AiContext, AiGenerationEvent, AiMessageContent, AiRole, GenerationPurpose, split_turn_notes,
};

// Match the complete RFC §6.4 runtime paragraph. Caller text, other notes and the
// individual playback markers on earlier assistant messages must remain verbatim.
const CUT_NOTE: &str = "[Cut answers, from the runtime: when the person cuts you off, your answer \
    stays whole in the conversation, followed by a mark that says how far they heard it. Only an \
    answer followed by such a mark was cut; every answer of yours without one was heard to its end.]";
const INSTRUCTION: &str = "A playback marker on an earlier reply tells you where the caller \
    interrupted it. Replies without a marker were heard in full. Use this context silently. \
    Speak only your reply to the caller.";

pub(super) fn configure(
    kit: &RoomKit,
    channel: &ChannelId,
    mode: &str,
) -> Result<String, ChannelError> {
    let prompt = match mode {
        "full" => return Ok(super::VOICE_PROMPT.into()),
        "brief" => format!("{}\n\n{INSTRUCTION}", super::VOICE_PROMPT),
        "off" => super::VOICE_PROMPT.into(),
        _ => {
            return Err(format!("unknown VOICE_CUT_NOTE '{mode}'; use brief, full, or off").into());
        }
    };
    install(kit, channel.clone())?;
    Ok(prompt)
}

fn install(kit: &RoomKit, channel: ChannelId) -> Result<(), ChannelError> {
    kit.hook(
        HookTrigger::BeforeAiGeneration,
        move |event: AiGenerationEvent, _: RoomContext| {
            if event.channel_id == channel && event.purpose == GenerationPurpose::Answer {
                event.ai_context.update(prepare);
            }
            std::future::ready(HookResult::allow(AllowOptions::default()))
        },
        HookOptions {
            name: "local voice playback context".into(),
            ..Default::default()
        },
    )?;
    Ok(())
}

fn prepare(context: &mut AiContext) {
    let Some(message) = context
        .messages
        .last_mut()
        .filter(|m| m.role == AiRole::User)
    else {
        return;
    };
    let AiMessageContent::Text(text) = &mut message.content else {
        return;
    };
    let (words, notes) = split_turn_notes(text);
    if words.is_empty() || notes.is_empty() {
        return;
    }
    let mut blocks: Vec<_> = notes.split("\n\n").collect();
    let Some(index) = blocks.iter().position(|block| *block == CUT_NOTE) else {
        return;
    };
    blocks.remove(index);
    *text = if blocks.len() == 1 {
        words.to_owned()
    } else {
        format!("{words}\n\n{}", blocks.join("\n\n"))
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{AiMessage, add_turn_note};

    fn input(notes: &[&str]) -> AiContext {
        let mut messages = vec![
            AiMessage::new(AiRole::Assistant, "Earlier reply with its playback marker."),
            AiMessage::new(AiRole::User, "I am testing."),
        ];
        // add_turn_note escapes a caller-supplied runtime mark. Get a real notes
        // envelope first, then place the framework's own cut note inside it.
        messages = add_turn_note(messages, "placeholder");
        let AiMessageContent::Text(text) = &mut messages[1].content else {
            unreachable!()
        };
        *text = text.replace("placeholder", &notes.join("\n\n"));
        AiContext {
            messages,
            system_prompt: Some("Speak briefly.".into()),
            ..Default::default()
        }
    }

    #[test]
    fn interruption_context_keeps_the_callers_words_and_the_previous_answer() {
        let mut context = input(&[CUT_NOTE]);
        let earlier = context.messages[0].clone();
        prepare(&mut context);
        assert_eq!(context.messages[0], earlier);
        assert_eq!(
            context.messages[1].content,
            AiMessageContent::Text("I am testing.".into())
        );
        assert_eq!(context.system_prompt, Some("Speak briefly.".into()));
    }

    #[test]
    fn other_notes_stay_in_their_original_role_and_order() {
        let mut context = input(&["First note.", CUT_NOTE, "Second note."]);
        prepare(&mut context);
        assert_eq!(
            context.messages,
            input(&["First note.", "Second note."]).messages
        );
        let original = context.clone();
        prepare(&mut context);
        assert_eq!(context, original);
    }

    #[test]
    fn quoted_or_similar_words_do_not_change_the_request() {
        let mut context = input(&["A caller mentioned [Cut answers, from the runtime]."]);
        let original = context.clone();
        prepare(&mut context);
        assert_eq!(context, original);
        context
            .messages
            .push(AiMessage::new(AiRole::User, CUT_NOTE));
        let original = context.clone();
        prepare(&mut context);
        assert_eq!(context, original);
    }
}
