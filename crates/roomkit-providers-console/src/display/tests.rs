use super::*;
use std::sync::Arc;
#[derive(Default, Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}
fn setup(markdown: bool, color: bool) -> (Display, Capture) {
    let output = Capture::default();
    let display = Display::new(CliChannelOptions {
        markdown,
        use_color: Some(color),
        ..CliChannelOptions::default()
    });
    display.lock().writer = Box::new(output.clone());
    (display, output)
}
#[test]
fn markdown_is_rendered_once_across_fragments_and_tool_calls() -> io::Result<()> {
    let (display, capture) = setup(true, false);
    display.message(
        "Other",
        "# Welcome\n\n- See [here](https://example.org)\n- `two`",
    )?;
    let mut stream = display.stream("Agent")?;
    stream.text("**Caf")?;
    stream.text("é**")?;
    stream.activity("\nTool done\n")?;
    stream.text("The end.")?;
    stream.finish()?;
    let text = capture.text();
    assert!(text.contains("Welcome\n• See here\n• two"));
    assert_eq!(text.matches("Café").count(), 1);
    assert!(text.find("Café") < text.find("Tool done"));
    assert!(text.ends_with("The end.\n\n"));
    assert!(!text.contains(['*', '\x1b']));
    Ok(())
}

#[test]
fn no_control_sequence_can_be_created_by_a_markdown_entity() -> io::Result<()> {
    let (display, capture) = setup(true, true);
    display.message("One", "**bold** &#27;[2J &#x9b;31m")?;
    let text = capture.text();
    assert!(text.contains("\x1b[1mbold\x1b[0m"));
    assert!(!text.contains("\x1b[2J"));
    assert!(!text.contains('\u{9b}'));
    Ok(())
}

#[test]
fn plain_stream_writes_immediately_and_does_not_repeat_on_finish() -> io::Result<()> {
    let (display, capture) = setup(false, false);
    let mut stream = display.stream("Agent")?;
    stream.text("First")?;
    assert_eq!(capture.text(), "\nAgent: First");
    stream.text(" second")?;
    stream.finish()?;
    assert_eq!(capture.text(), "\nAgent: First second\n\n");
    Ok(())
}

#[test]
fn idle_prompt_does_not_redraw_and_cancel_removes_only_the_preview() -> io::Result<()> {
    let (display, capture) = setup(true, false);
    display.refresh(42, "pending", "Idle")?;
    let previous = capture.text();
    display.refresh(42, "pending", "Idle")?;
    assert_eq!(previous, capture.text());
    let mut stream = display.stream("Agent")?;
    stream.text("aborted")?;
    drop(stream);
    display.refresh(42, "pending", "Idle")?;
    assert_eq!(capture.text().matches("aborted").count(), 1);
    assert!(capture.text().contains("pending"));
    Ok(())
}

#[test]
fn interleaved_replies_keep_the_current_speaker_visible() -> io::Result<()> {
    let (display, capture) = setup(true, false);
    display.refresh(80, "next", "Working")?;
    let mut first = display.stream("Ada")?;
    let mut second = display.stream("Mira")?;
    first.text("text")?;
    second.text("visible")?;
    drop(first);
    display.refresh(80, "next", "Working")?;
    assert!(capture.text().contains("Mira: visible"));
    Ok(())
}

#[test]
fn completed_paragraphs_flush_before_the_stream_ends_but_fences_stay_whole() -> io::Result<()> {
    let (display, capture) = setup(true, false);
    let mut stream = display.stream("Agent")?;
    stream.thinking("one")?;
    stream.thinking(" thought")?;
    stream.text("First.\n")?;
    stream.text("\n```rust\nline one\n\nline two")?;
    assert!(capture.text().contains("First."));
    assert!(capture.text().contains("💭 one thought"));
    assert!(!capture.text().contains("line one"));
    stream.text("\n```\n\nLast.")?;
    assert!(capture.text().contains("line one\n\nline two"));
    drop(stream);
    assert_eq!(capture.text().matches("Last.").count(), 1);
    Ok(())
}
