//! A separate process owns the terminal throughout each run.
#![cfg(target_os = "linux")]

use roomkit::{
    AttachChannelOptions, Channel, ChannelError, CliChannelOptions, CliRunOptions,
    CreateRoomOptions, RoomKit, RoomKitOptions,
    model::{
        ChannelBinding, ChannelId, ChannelType, EventSource, Room, RoomContext, RoomEvent,
        TextContent,
    },
};
use roomkit_providers_console::{CliConsole, RoomKitConsole};
use std::{
    io::{self, Write},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

#[test]
fn terminal() -> Result<(), ChannelError> {
    if let Ok(mode) = std::env::var("ROOMKIT_CONSOLE_FIXTURE") {
        return tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?
            .block_on(fixture(&mode));
    }
    let result = Command::new("python3")
        .args(["-I", "-c", include_str!("terminal.py")])
        .arg(std::env::current_exe()?)
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

async fn fixture(mode: &str) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    if mode == "dashboard" {
        let board = RoomKitConsole::new(&kit, room).await?;
        board.run().await?;
        return Ok(());
    }
    let terminal = CliConsole::new(CliChannelOptions {
        console: true,
        markdown: false,
        use_color: Some(mode == "color"),
        ..CliChannelOptions::default()
    });
    let cli = terminal.channel();
    kit.register_channel(cli.clone())?;
    kit.attach_channel(&room, &cli.channel_id(), AttachChannelOptions::default())
        .await?;
    let row = RoomEvent::new(
        room.clone(),
        EventSource::new(ChannelId::new("agent-mira")?, ChannelType::AI),
        TextContent::new("**Ready**"),
    );
    let binding = ChannelBinding::new(cli.channel_id(), room.clone(), ChannelType::CLI);
    cli.deliver(row, binding, RoomContext::new(Room::new(room.clone())))
        .await?;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&calls);
    let mut options = CliRunOptions {
        status_extra: Some(Arc::new(|| Some("Fixture".into()))),
        ..CliRunOptions::default()
    };
    options.commands.get_or_insert_default().insert(
        "do".into(),
        Arc::new(move |arg| {
            let calls = Arc::clone(&seen);
            Box::pin(async move {
                calls
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(format!("begin-{arg}"));
                if arg == "wait" {
                    std::future::pending::<()>().await;
                }
                if arg == "slow" {
                    tokio::time::sleep(Duration::from_millis(260)).await;
                }
                calls
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(format!("end-{arg}"));
                Ok(())
            })
        }),
    );
    let run = terminal.run(&kit, &room, options);
    if mode == "cancel" {
        assert!(
            tokio::time::timeout(Duration::from_millis(500), run)
                .await
                .is_err()
        );
    } else {
        run.await?;
    }
    writeln!(
        io::stdout(),
        "calls={:?}",
        *calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    )?;
    Ok(())
}
