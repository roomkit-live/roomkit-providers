# RoomKit terminal consoles

Use `CliConsole` for a text conversation or `RoomKitConsole` to watch an
existing voice room. Both run inside the application. The core SDK owns
routing and hooks. This crate owns the terminal through Crossterm.

## Chat with a pinned prompt

Register the channel returned by the console. Attach your agent to the
same room before starting the loop.

```rust,no_run
use roomkit::{
    AttachChannelOptions, Channel, ChannelError, CliChannelOptions, CliRunOptions,
    CreateRoomOptions, RoomKit, RoomKitOptions,
};
use roomkit_providers_console::CliConsole;

# async fn chat() -> Result<(), ChannelError> {
let kit = RoomKit::new(RoomKitOptions::default());
let room = kit.create_room(CreateRoomOptions::default()).await?.id;
let console = CliConsole::new(CliChannelOptions {
    console: true,
    markdown: true,
    ..CliChannelOptions::default()
});
let channel = console.channel();
kit.register_channel(channel.clone())?;
kit.attach_channel(&room, &channel.channel_id(), AttachChannelOptions::default()).await?;
console.run(&kit, &room, CliRunOptions::default()).await?;
# Ok(())
# }
```

- Both flags default to false. Set `console` or `markdown` to render headings,
  emphasis, code, lists and link labels. In a terminal, the pinned prompt
  shows a moving preview. Completed text enters scrollback once. Markdown
  is formatted when a reply ends or reaches a tool call.
- Enter queues a line. Escape cancels the active submission and keeps
  queued lines. Ctrl+C, Ctrl+D, `q`, `exit` and `quit` close the prompt and
  discard pending submissions. Paste inserts a single line for review.
- The status line shows the queue, `CliRunOptions::status_extra` and any
  model and context usage reported by the current ACP agent. Tool activity
  appears above the prompt. The shell uses the SDK's command handlers,
  recipient selection and visibility rules.
- Redirecting stdin or stdout selects the sequential loop. It respects
  `use_color`. Plain text streams immediately and Markdown is buffered.
  The terminal supports typing and backspace at the end of the line.

## Observe a voice call

Use the same kit and room as the voice channel. Start the dashboard
before speech begins so it can observe the first events.

```rust,no_run
use roomkit::{ChannelError, ConversationStore, RoomKit, model::RoomId};
use roomkit_providers_console::RoomKitConsole;

async fn watch(kit: &RoomKit<impl ConversationStore>, room: RoomId) -> Result<(), ChannelError> {
    let dashboard = RoomKitConsole::new(kit, room).await?;
    dashboard.run().await?;
    Ok(())
}
```

The dashboard shows audio levels, speech activity, partial and final
transcripts, synthesis, interruptions and tool outcomes. It depends on
the events emitted by the configured voice pipeline. It keeps at most 100
history entries in memory and never displays tool arguments or results.
A new voice session clears that room's display. Use a dedicated room per
call if the calls must be isolated.

Press Q or Escape to leave the alternate screen. Dropping the dashboard
removes its observers. The call continues. For a noninteractive display,
use `snapshot(columns, rows)` to obtain plain text. Only one interactive
console can own the terminal at a time.

## Verification

Run `cargo test -p roomkit-providers-console`. The Linux tests use
Python 3's standard library to drive the Rust process through pipes
and a pseudo-terminal. No audio device, credentials or network are needed.
