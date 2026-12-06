//! Feed speech models a phrase while the LLM is writing the next one.
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::ChannelError;

/// Whether a phrase contains more than punctuation and whitespace.
pub fn has_speech(text: &str) -> bool {
    text.chars()
        .any(|c| !c.is_whitespace() && !",.!?…;:«»“”".contains(c))
}

type Text<'a> = BoxStream<'a, Result<String, ChannelError>>;

/// Yield speakable phrases without waiting for the input to close.
pub fn phrases(input: Text<'_>) -> Text<'_> {
    stream::try_unfold(
        (input, String::new(), false),
        |(mut input, mut buf, mut ended)| async move {
            loop {
                if let Some(at) = boundary(&buf).or_else(|| ended.then_some(buf.len())) {
                    let rest = buf.split_off(at);
                    let phrase = buf.trim().to_owned();
                    buf = rest;
                    if has_speech(&phrase) {
                        return Ok(Some((phrase, (input, buf, ended))));
                    }
                    if ended && buf.is_empty() {
                        return Ok(None);
                    }
                    continue;
                }
                match input.try_next().await? {
                    Some(delta) => buf.push_str(&delta),
                    None => ended = true,
                }
            }
        },
    )
    .boxed()
}

fn boundary(buf: &str) -> Option<usize> {
    let mut last_space = None;
    let mut previous = ' ';
    for (count, (i, c)) in buf.char_indices().enumerate() {
        if c == '\n' {
            return Some(i + 1);
        }
        // Submit a completed sentence even if the LLM pauses before its next token.
        if matches!(c, '!' | '?' | '…')
            || (c == '.' && !previous.is_ascii_digit() && i + 1 == buf.len())
        {
            return Some(i + c.len_utf8());
        }
        if c.is_whitespace() {
            if matches!(previous, '.' | '!' | '?' | '…' | ';' | ':')
                || (previous == ',' && count >= 24)
            {
                return Some(i + c.len_utf8());
            }
            last_space = Some(i + c.len_utf8());
        }
        if count >= 80 {
            return Some(last_space.unwrap_or(i));
        }
        previous = c;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_separator_cannot_be_spoken_alone() {
        assert!(!has_speech(" , ; "));
        assert!(has_speech("1, 2"));
    }

    #[tokio::test]
    async fn punctuation_split_across_tokens_does_not_synthesize_an_extra_phrase() {
        let input = stream::iter(["Ah bon ?", "!", " ", "Exact."].map(|s| Ok(s.to_owned())));
        assert_eq!(
            phrases(input.boxed())
                .try_collect::<Vec<_>>()
                .await
                .unwrap(),
            ["Ah bon ?", "Exact."]
        );
    }

    #[tokio::test]
    async fn preserves_decimals_and_words_split_across_tokens() {
        let input = stream::iter(
            [
                "Il reste 3.",
                "5 litres. ",
                "Merci",
                " beaucoup !",
                "\nÇa va",
            ]
            .map(|s| Ok(s.to_owned())),
        );
        let parts = phrases(input.boxed())
            .try_collect::<Vec<_>>()
            .await
            .unwrap();
        assert_eq!(parts, ["Il reste 3.5 litres.", "Merci beaucoup !", "Ça va"]);
    }

    #[tokio::test]
    async fn first_phrase_does_not_wait_for_the_end_of_the_llm_stream() {
        let input = stream::once(async { Ok("Bonjour.".to_owned()) }).chain(stream::pending());
        assert_eq!(
            phrases(input.boxed()).try_next().await.unwrap().as_deref(),
            Some("Bonjour.")
        );
    }
}
