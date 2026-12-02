//! Cut a bounded prefix in ordinary `o200k_base` tokens, without encoding the
//! entire remaining suffix again after every cut.
use super::{LIMIT, Result, python_space};
use tiktoken_rs::{CoreBPE, Rank};

fn window(text: &str, limit: usize, tok: &CoreBPE) -> (usize, Vec<Rank>) {
    let mut span = limit * 4;
    loop {
        let end = text
            .char_indices()
            .nth(span)
            .map_or(text.len(), |(pos, _)| pos);
        let tokens = tok.encode_ordinary(text.split_at(end).0);
        if end == text.len() || tokens.len() > limit {
            return (end, tokens);
        }
        span = span.saturating_mul(2);
    }
}

pub(super) fn fits(text: &str, lead: &str, tok: &CoreBPE) -> bool {
    let (end, tokens) = window(text, LIMIT, tok);
    end == text.len()
        && tokens.len() <= LIMIT
        && (lead.is_empty() || tok.count_ordinary(&format!("{lead}{text}")) <= LIMIT)
}

pub(super) fn cut(text: &str, limit: usize, tok: &CoreBPE) -> Result<usize> {
    let (_, encoded) = window(text, limit, tok);
    if encoded.len() <= limit {
        return Ok(text.len());
    }
    let decoded = tok.decode_bytes(encoded.split_at(limit).0)?;
    let prefix = text.split_at(text.floor_char_boundary(decoded.len())).0;
    let mut end = sentence_end(prefix)
        .or_else(|| prefix.rfind(' ').map(|pos| pos + 1))
        .unwrap_or(prefix.len());
    // A trailing space may encode differently once removed from the following word.
    while end > 0 {
        let piece = text.split_at(end).0;
        if tok.count_ordinary(piece) <= limit {
            return Ok(end);
        }
        let previous = text.floor_char_boundary(end - 1);
        end = text
            .split_at(previous)
            .0
            .rfind(' ')
            .filter(|pos| *pos > 0)
            .map_or(previous, |pos| pos + 1);
    }
    Err("append token limit cannot fit one UTF-8 character".into())
}

fn sentence_end(text: &str) -> Option<usize> {
    let mut boundary = None;
    let mut punctuation = false;
    let mut chars = text.char_indices().peekable();
    while let Some((pos, ch)) = chars.next() {
        let sentence_space = punctuation && python_space(ch);
        if sentence_space || ch == '\n' {
            while chars
                .next_if(|(_, next)| {
                    if sentence_space {
                        python_space(*next)
                    } else {
                        *next == '\n'
                    }
                })
                .is_some()
            {}
            if pos > 0 {
                boundary = Some(chars.peek().map_or(text.len(), |(next, _)| *next));
            }
        }
        punctuation = matches!(ch, '.' | '!' | '?');
    }
    boundary
}
