//! Keep the player out of the RoomKit synthesis example. PCM writes provide backpressure.
use roomkit::ChannelError;
use std::process::Stdio;
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    process::{Child, Command},
};

pub(super) struct Output {
    pub(super) writer: Box<dyn AsyncWrite + Unpin>,
    player: Option<Child>,
}

impl Output {
    pub(super) fn open(raw: bool) -> Result<Self, ChannelError> {
        if raw {
            return Ok(Self {
                writer: Box::new(tokio::io::stdout()),
                player: None,
            });
        }
        let mut player = Command::new("ffplay")
            .args([
                "-nodisp",
                "-autoexit",
                "-loglevel",
                "error",
                "-f",
                "s16le",
                "-ar",
                "16000",
                "-ch_layout",
                "mono",
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("could not start ffplay: {e}"))?;
        let writer = Box::new(player.stdin.take().ok_or("ffplay input was not piped")?);
        Ok(Self {
            writer,
            player: Some(player),
        })
    }
    pub(super) async fn finish(mut self) -> Result<(), ChannelError> {
        self.writer.shutdown().await?;
        drop(self.writer);
        if let Some(mut player) = self.player
            && !player.wait().await?.success()
        {
            return Err("ffplay could not play the audio".into());
        }
        Ok(())
    }
}
