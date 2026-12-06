//! Keep a local model's inline reasoning out of the spoken Markdown stream.
use roomkit::voice::TtsStreamFilter;
use shared::SpokenMarkdown;

const OPEN: &str = "think>";
const CLOSE: &str = "/think>";

#[derive(Clone, Default)]
pub(super) struct LocalSpeechText {
    markdown: SpokenMarkdown,
    partial: String,
    depth: usize,
}

impl TtsStreamFilter for LocalSpeechText {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn feed(&mut self, chunk: &str) -> String {
        let mut input = std::mem::take(&mut self.partial);
        input.push_str(chunk);
        let mut rest = input.as_str();
        let mut visible = String::new();
        while let Some((before, tag)) = rest.split_once('<') {
            if self.depth == 0 {
                visible.push_str(before);
            }
            if let Some(after) = tag.strip_prefix(OPEN) {
                self.depth = self.depth.saturating_add(1);
                rest = after;
            } else if let Some(after) = tag.strip_prefix(CLOSE) {
                if self.depth == 1 {
                    visible.push(' ');
                }
                self.depth = self.depth.saturating_sub(1);
                rest = after;
            } else if OPEN.starts_with(tag) || CLOSE.starts_with(tag) {
                self.partial.push('<');
                self.partial.push_str(tag);
                rest = "";
                break;
            } else {
                if self.depth == 0 {
                    visible.push('<');
                }
                rest = tag;
            }
        }
        if self.depth == 0 {
            visible.push_str(rest);
        }
        self.markdown.feed(&visible)
    }

    fn end_segment(&mut self) -> String {
        self.markdown.end_segment()
    }

    fn flush(&mut self) -> String {
        let mut out = String::new();
        if self.depth == 0 {
            out.push_str(&self.markdown.feed(&self.partial));
        }
        out.push_str(&self.markdown.flush());
        self.reset();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_tags_can_span_deltas_and_segments() {
        let mut filter = LocalSpeechText::default();
        let mut reply = filter.feed("Hello <thi");
        reply.push_str(&filter.end_segment());
        for token in [
            "nk>private ",
            "<think>detail</think>",
            " thoughts</th",
            "ink>**world**",
            "</thi",
            "nk>!",
        ] {
            reply.push_str(&filter.feed(token));
        }
        reply.push_str(&filter.flush());
        assert_eq!(reply.trim(), "Hello world!");
        assert_eq!(filter.apply("2 < 3"), "2 < 3");
        assert_eq!(filter.apply("<think>unfinished"), "");
        assert_eq!(filter.apply("Done."), "Done.");
    }
}
