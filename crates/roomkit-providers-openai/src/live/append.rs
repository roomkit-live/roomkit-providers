//! Bounded appends for a host without a model tokenizer. Preserve the runtime's
//! quotation and data-block boundaries across independent instructions.
use super::{Result, connection::Connection};
use roomkit_core::rules::transcript::FENCED_TAGS;
use serde_json::json;

const LIMIT: usize = 450;
const FRAME_RESERVE: usize = 32;

pub(super) async fn append(connection: &Connection, kind: &str, text: &str) -> Result<()> {
    for content in Pieces::new(text) {
        connection
            .send(json!({"type":kind,"delegation_id":null,"content":content}))
            .await?;
    }
    Ok(())
}

struct Pieces<'a> {
    remaining: &'a str,
    opening: String,
}
impl<'a> Pieces<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            remaining: text.trim(),
            opening: String::new(),
        }
    }
}
impl Iterator for Pieces<'_> {
    type Item = String;
    fn next(&mut self) -> Option<String> {
        if self.remaining.is_empty() {
            return None;
        }
        let mut piece = std::mem::take(&mut self.opening);
        if piece.len() + self.remaining.len() <= LIMIT {
            piece.push_str(std::mem::take(&mut self.remaining));
            return Some(piece);
        }
        let available = LIMIT - FRAME_RESERVE - piece.len();
        let mut end = self.remaining.floor_char_boundary(available);
        // Keep the tag and its terminating newline together even near a cut.
        let prefix = self.remaining.get(..end)?;
        if let Some(pos) = prefix.rfind('<')
            && let Some(rest) = self.remaining.get(pos..)
            && let Some((_, length, _)) = tag_at(rest)
            && pos + length > end
        {
            end = pos;
        }
        let (body, rest) = self.remaining.split_at(end);
        piece.push_str(body);
        self.remaining = rest;
        if let Some(frame) = open_frame(&piece) {
            let (opening, closing) = frame.edges();
            if let Some(rest) = self
                .remaining
                .strip_prefix(closing.trim_start_matches('\n'))
            {
                self.remaining = rest;
            } else {
                self.opening = opening;
            }
            piece.push_str(&closing);
        }
        Some(piece)
    }
}

enum Frame {
    Quote(String),
    Block(&'static str),
}
impl Frame {
    fn edges(self) -> (String, String) {
        match self {
            Self::Quote(lead) => (lead, "”".into()),
            Self::Block(name) => (format!("<{name}>\n"), format!("\n</{name}>")),
        }
    }
}
/// A complete runtime delimiter at the beginning of this slice.
fn tag_at(text: &str) -> Option<(&'static str, usize, bool)> {
    let rest = text.strip_prefix('<')?;
    let (rest, closing) = rest.strip_prefix('/').map_or((rest, false), |s| (s, true));
    let suffix = if closing { ">" } else { ">\n" };
    FENCED_TAGS.iter().find_map(|&tag| {
        rest.strip_prefix(tag)?.starts_with(suffix).then_some((
            tag,
            1 + usize::from(closing) + tag.len() + suffix.len(),
            closing,
        ))
    })
}
fn open_frame(piece: &str) -> Option<Frame> {
    let mut frame = None;
    for (pos, ch) in piece.char_indices() {
        match (&frame, ch) {
            (Some(Frame::Quote(_)), '”') => frame = None,
            (None, '“') => {
                let line = piece.get(..pos)?.rsplit('\n').next().unwrap_or_default();
                // A long lead cannot take the space needed for the quoted data.
                let lead = if line.len() + 3 <= LIMIT / 4 {
                    line
                } else {
                    ""
                };
                frame = Some(Frame::Quote(format!("{lead}“")));
            }
            (_, '<') => {
                if let Some((name, _, closing)) = tag_at(piece.get(pos..)?) {
                    match &frame {
                        None if !closing => frame = Some(Frame::Block(name)),
                        Some(Frame::Block(current)) if closing && *current == name => frame = None,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_quoted_and_fenced_data_remain_inside_their_frames() {
        for (opening, closing) in [
            ("Say this: “", "”"),
            ("<tool_result>\n", "\n</tool_result>"),
        ] {
            let source = format!(
                "A trusted instruction.\n{opening}{}{closing}",
                "DATA🌬 ".repeat(240)
            );
            let pieces: Vec<_> = Pieces::new(&source).collect();
            assert!(pieces.len() > 2);
            for p in &pieces {
                assert!(p.len() <= LIMIT);
                if p.contains("DATA") {
                    assert!(p.contains(opening) && p.ends_with(closing), "{p}");
                }
            }
            assert_eq!(
                pieces.iter().map(|p| p.matches('🌬').count()).sum::<usize>(),
                240
            );
        }
    }
    #[test]
    fn no_cut_breaks_a_tag_delimiter_or_utf8() {
        for offset in 392..430 {
            let text = format!(
                "{}<tool_result>\n{}\n</tool_result>",
                "x".repeat(offset),
                "🌬".repeat(300)
            );
            for p in Pieces::new(&text) {
                assert!(p.len() <= LIMIT);
                if p.contains('🌬') {
                    assert!(p.contains("<tool_result>\n") && p.ends_with("</tool_result>"));
                }
            }
        }
    }
}
