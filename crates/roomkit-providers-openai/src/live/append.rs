//! GPT-Live limits each append to 450 ordinary `o200k_base` tokens. Context
//! injected by the channel also keeps its quotation and data-block boundaries.
mod tokens;
use super::{Result, connection::Connection};
use roomkit_core::rules::transcript::FENCED_TAGS;
use serde_json::json;

const LIMIT: usize = 450;
const FRAME_RESERVE: usize = 32;

pub(super) fn python_space(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}')
}

pub(super) enum Context<'a> {
    Injection,
    Instructions,
    Delegation(&'a str),
}

pub(super) async fn send(
    connection: &Connection,
    kind: &str,
    context: Context<'_>,
    text: &str,
) -> Result<()> {
    let (delegation_id, framed) = match context {
        Context::Injection => (None, true),
        Context::Instructions => (None, false),
        Context::Delegation(id) => (Some(id), false),
    };
    let text = text.trim_matches(python_space);
    if text.is_empty() {
        return Ok(());
    }
    // One token holds at least one byte. Small appends need no encoding.
    if text.len() <= LIMIT {
        return connection
            .send(json!({"type":kind,"delegation_id":delegation_id,"content":text}))
            .await;
    }
    let text = text.to_owned();
    // Loading the embedded vocabulary and encoding long text must leave the audio loop available.
    let pieces = tokio::task::spawn_blocking(move || chunks(&text, framed)).await??;
    for content in pieces {
        connection
            .send(json!({"type":kind,"delegation_id":delegation_id,"content":content}))
            .await?;
    }
    Ok(())
}

fn chunks(text: &str, framed: bool) -> Result<Vec<String>> {
    let tok = tiktoken_rs::o200k_base_singleton();
    let mut remaining = text.trim_matches(python_space);
    let mut opening = String::new();
    let mut pieces = Vec::new();
    while !remaining.is_empty() {
        if tokens::fits(remaining, &opening, tok) {
            opening.push_str(remaining);
            pieces.push(opening);
            break;
        }
        // Shorten an expensive quote lead only if the remainder needs another cut.
        if opening.ends_with('“') && tok.count_ordinary(&opening) > LIMIT / 4 {
            opening = "“".into();
        }
        let room = if framed {
            LIMIT - FRAME_RESERVE - tok.count_ordinary(&opening)
        } else {
            LIMIT
        };
        let mut end = tokens::cut(remaining, room, tok)?;
        if framed
            && let Some(pos) = remaining.split_at(end).0.rfind('<')
            && let Some((_, length, _)) = tag_at(remaining.split_at(pos).1)
            && pos + length > end
        {
            end = pos;
        }
        let (body, rest) = remaining.split_at(end);
        let mut piece = std::mem::take(&mut opening);
        piece.push_str(body);
        remaining = rest;
        if framed && let Some(frame) = open_frame(&piece) {
            let (lead, closing) = frame.edges();
            piece.truncate(piece.trim_end_matches(python_space).len());
            remaining = remaining.trim_start_matches(python_space);
            if let Some(after) = remaining.strip_prefix(closing.trim()) {
                remaining = after.trim_start_matches(python_space);
                piece.push_str(&closing);
            } else if let Some(before) = piece.strip_suffix(lead.trim())
                && open_frame(before).is_none()
            {
                piece.truncate(before.trim_end_matches(python_space).len());
                opening = lead;
            } else {
                piece.push_str(&closing);
                opening = lead;
            }
        }
        if !piece.is_empty() {
            pieces.push(piece);
        }
    }
    Ok(pieces)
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
                let lead = if line.chars().nth(120).is_none() {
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
    fn plain_appends_match_python_o200k_boundaries() {
        let cases = [
            ("word ".repeat(450), vec![2249]),
            ("word ".repeat(451), vec![2245, 9]),
            (
                format!("{}end!  \n   {}", "word ".repeat(375), "界 ".repeat(250)),
                vec![1885, 900, 99],
            ),
            (
                format!("{}\n   {}", "中 ".repeat(441), "界 ".repeat(250)),
                vec![1765, 899, 103],
            ),
            ("🌬".repeat(350), vec![900, 500]),
            ("<|endoftext|> ".repeat(180), vec![896, 896, 727]),
        ];
        for (text, expected_bytes) in cases {
            let pieces = chunks(&text, false).unwrap();
            assert_eq!(
                pieces.iter().map(String::len).collect::<Vec<_>>(),
                expected_bytes
            );
            assert_eq!(pieces.concat(), text.trim());
            assert!(
                pieces
                    .iter()
                    .all(|p| tiktoken_rs::o200k_base_singleton().count_ordinary(p) <= LIMIT)
            );
        }
    }
    #[test]
    fn an_append_at_the_token_limit_is_spoken_once_even_with_a_quote() {
        let text = format!("Say: “{}”", "word ".repeat(445));
        assert!(text.len() > LIMIT);
        assert_eq!(chunks(&text, true).unwrap(), [text]);
    }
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
            let pieces: Vec<_> = chunks(&source, true).unwrap();
            assert!(pieces.len() > 1);
            for p in &pieces {
                assert!(tiktoken_rs::o200k_base_singleton().count_ordinary(p.as_str()) <= LIMIT);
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
        // Each 界 takes one token. At offsets 415..=417 the raw cut splits the opening tag.
        for offset in 412..=419 {
            let text = format!(
                "{}<tool_result>\n{}\n</tool_result>",
                "界".repeat(offset),
                "🌬".repeat(300)
            );
            for p in chunks(&text, true).unwrap() {
                assert!(tiktoken_rs::o200k_base_singleton().count_ordinary(p.as_str()) <= LIMIT);
                if p.contains('🌬') {
                    assert!(p.contains("<tool_result>\n") && p.ends_with("</tool_result>"));
                }
            }
        }
    }
}
