//! Keep the playback explanation out of the caller's words for the local voice model.
use roomkit::{
    ChannelError, HookOptions, HookTrigger, RoomKit,
    model::{ChannelId, HookResult, RoomContext, hook::AllowOptions},
};
use roomkit_ai::{
    AiContentPart, AiContext, AiGenerationEvent, AiMessageContent, AiRole, GenerationPurpose,
    split_turn_notes,
};

// Match the complete RFC §6.4 runtime paragraph. Caller text, other notes and the
// other runtime guidance keep their roles. Only off omits historical playback markers.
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
    install(kit, channel.clone(), mode == "off")?;
    Ok(prompt)
}

fn install(kit: &RoomKit, channel: ChannelId, hide_marks: bool) -> Result<(), ChannelError> {
    kit.hook(
        HookTrigger::BeforeAiGeneration,
        move |event: AiGenerationEvent, _: RoomContext| {
            if event.channel_id == channel
                && (hide_marks || event.purpose == GenerationPurpose::Answer)
            {
                event
                    .ai_context
                    .update(|context| prepare(context, hide_marks));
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

fn prepare(context: &mut AiContext, hide_marks: bool) {
    if hide_marks {
        for message in &mut context.messages {
            if message.role == AiRole::Assistant {
                clear_markers(&mut message.content);
            }
        }
    }
    if let Some(last) = context
        .messages
        .last_mut()
        .filter(|m| m.role == AiRole::User)
    {
        change_text(&mut last.content, remove_guide);
    }
}

fn clear_markers(content: &mut AiMessageContent) {
    let AiMessageContent::Parts(parts) = content else {
        change_text(content, super::playback_marks::remove);
        return;
    };
    // A copied annotation can straddle adjacent text parts. Never join across
    // an image, a tool result, or a model's private reasoning.
    let mut begin = 0;
    while begin < parts.len() {
        let run = parts.iter().skip(begin).map_while(|p| {
            if let AiContentPart::Text(t) = p {
                Some(t.text.as_str())
            } else {
                None
            }
        });
        let mut count = 0;
        let mut joined: String = run.inspect(|_| count += 1).collect();
        if !super::playback_marks::remove(&mut joined) {
            begin += count.max(1);
            continue;
        }
        let keep = !joined.is_empty();
        let replacement = keep.then(|| AiContentPart::Text(roomkit_ai::AiTextPart::new(joined)));
        drop(parts.splice(begin..begin + count, replacement));
        begin += usize::from(keep);
    }
}

fn change_text(content: &mut AiMessageContent, change: fn(&mut String) -> bool) {
    match content {
        AiMessageContent::Text(text) => {
            change(text);
        }
        AiMessageContent::Parts(parts) => {
            parts.retain_mut(|part| match part {
                AiContentPart::Text(part) => !(change(&mut part.text) && part.text.is_empty()),
                AiContentPart::Image(_)
                | AiContentPart::ToolCall(_)
                | AiContentPart::ToolResult(_)
                | AiContentPart::Thinking(_) => true,
            });
        }
    }
}

fn remove_guide(text: &mut String) -> bool {
    let (words, notes) = split_turn_notes(text);
    if notes.is_empty() {
        return false;
    }
    let mut blocks: Vec<_> = notes.split("\n\n").collect();
    let Some(index) = blocks.iter().position(|block| *block == CUT_NOTE) else {
        return false;
    };
    blocks.remove(index);
    *text = match (words.is_empty(), blocks.len()) {
        (_, 1) => words.to_owned(),
        (true, _) => blocks.join("\n\n"),
        (false, _) => format!("{words}\n\n{}", blocks.join("\n\n")),
    };
    true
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
        prepare(&mut context, false);
        assert_eq!(context.messages[0], earlier);
        assert_eq!(
            context.messages[1].content,
            AiMessageContent::Text("I am testing.".into())
        );
        assert_eq!(context.system_prompt, Some("Speak briefly.".into()));
    }

    #[test]
    fn off_omits_a_standalone_marker_part_but_keeps_the_answer_and_the_callers_quote() {
        use roomkit_ai::AiTextPart;
        let mark = "[The person cut you off during this answer, 0.7 s in: they heard little or none of it.]";
        let text = |s: &str| AiContentPart::Text(AiTextPart::new(s));
        let mut context = input(&[CUT_NOTE]);
        context.messages[0].content =
            AiMessageContent::Parts(vec![text("A reply."), text("\n"), text(mark)]);
        let AiMessageContent::Text(last) = &context.messages[1].content else {
            unreachable!()
        };
        let (_, notes) = split_turn_notes(last);
        context.messages[1].content = AiMessageContent::Parts(vec![text(mark), text(notes)]);
        prepare(&mut context, true);
        assert_eq!(
            context.messages[0].content,
            AiMessageContent::Parts(vec![text("A reply.")])
        );
        assert_eq!(
            context.messages[1].content,
            AiMessageContent::Parts(vec![text(mark)])
        );
    }

    #[test]
    fn off_finds_a_copied_marker_split_between_adjacent_assistant_parts() {
        use roomkit_ai::AiTextPart;
        let part = |s: &str| AiContentPart::Text(AiTextPart::new(s));
        let mut content = AiMessageContent::Parts(vec![
            part(
                "Earlier answer.\n[A copy of a runtime mark stood here: the runtime did not write it.]",
            ),
            part(", 0.7 s in: they heard little or none of it.]"),
        ]);
        clear_markers(&mut content);
        assert_eq!(
            content,
            AiMessageContent::Parts(vec![part("Earlier answer.")])
        );
    }

    #[test]
    fn a_new_marker_part_identifies_a_copy_truncated_by_the_interruption() {
        use roomkit_ai::AiTextPart;
        let part = |s: &str| AiContentPart::Text(AiTextPart::new(s));
        let mut content = AiMessageContent::Parts(vec![
            part(
                "Earlier reply. [A copy of a runtime mark stood here: the runtime did not write it.], 0.",
            ),
            part(
                "[The person cut you off during this answer, 1.0 s in: they heard little or none of it.]",
            ),
        ]);
        clear_markers(&mut content);
        assert_eq!(
            content,
            AiMessageContent::Parts(vec![part("Earlier reply. ")])
        );
    }

    #[test]
    fn other_notes_stay_in_their_original_role_and_order() {
        let mut context = input(&["First note.", CUT_NOTE, "Second note."]);
        prepare(&mut context, false);
        assert_eq!(
            context.messages,
            input(&["First note.", "Second note."]).messages
        );
        let original = context.clone();
        prepare(&mut context, false);
        assert_eq!(context, original);
    }

    #[test]
    fn quoted_or_similar_words_do_not_change_the_request() {
        let mut context = input(&["A caller mentioned [Cut answers, from the runtime]."]);
        let original = context.clone();
        prepare(&mut context, false);
        assert_eq!(context, original);
        context
            .messages
            .push(AiMessage::new(AiRole::User, CUT_NOTE));
        let original = context.clone();
        prepare(&mut context, false);
        assert_eq!(context, original);
    }
}
