//! Only the played text and turn identifiers cross for request stitching.
//! Never copy callers' audio into the request context.
use roomkit::voice::{ConversationTurn, TtsContext, transcription::TranscriptionRole};
use serde::Deserialize;

#[derive(Deserialize)]
struct HistoryEntry {
    turn_id: String,
    role: TranscriptionRole,
    participant_id: String,
    text: String,
    played_ms: Option<u64>,
    interrupted: bool,
}

#[derive(Deserialize)]
struct History {
    context_id: String,
    next_turn_id: String,
    turns: Vec<HistoryEntry>,
}
pub(super) fn context(raw: &str) -> serde_json::Result<TtsContext> {
    let ctx: History = serde_json::from_str(raw)?;
    Ok(TtsContext {
        context_id: ctx.context_id,
        next_turn_id: ctx.next_turn_id,
        turns: ctx
            .turns
            .into_iter()
            .map(|turn| ConversationTurn {
                turn_id: turn.turn_id,
                role: turn.role,
                participant_id: turn.participant_id,
                text: turn.text,
                played_ms: turn.played_ms,
                interrupted: turn.interrupted,
                audio: None,
            })
            .collect(),
    })
}

#[derive(Deserialize)]
struct Line {
    speaker: String,
    text: String,
    style: Option<String>,
}
impl From<Line> for roomkit::voice::DialogueTurn {
    fn from(line: Line) -> Self {
        Self {
            speaker: line.speaker,
            text: line.text,
            style: line.style,
        }
    }
}
pub(super) fn lines(raw: &str) -> serde_json::Result<Vec<roomkit::voice::DialogueTurn>> {
    Ok(serde_json::from_str::<Vec<Line>>(raw)?
        .into_iter()
        .map(Into::into)
        .collect())
}
pub(super) fn line(raw: &str) -> Result<roomkit::voice::DialogueTurn, roomkit::ChannelError> {
    Ok(serde_json::from_str::<Line>(raw)?.into())
}
