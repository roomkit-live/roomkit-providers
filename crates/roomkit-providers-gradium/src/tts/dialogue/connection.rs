//! Keep reading control frames while the application plays queued audio.
//! The session owns both channels. Dropping it also closes the socket.
use crate::wire;
use roomkit::ChannelError;
use roomkit_providers_client::realtime::Socket;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

type Packet = Result<Value, ChannelError>;
type Command = (Value, oneshot::Sender<Result<(), ChannelError>>);
pub(super) struct Connection {
    commands: mpsc::Sender<Command>,
    packets: mpsc::Receiver<Packet>,
}

impl Connection {
    pub(super) fn start(socket: Socket) -> Self {
        let (commands, input) = mpsc::channel(1);
        let (output, packets) = mpsc::channel(128);
        tokio::spawn(pump(socket, input, output));
        Self { commands, packets }
    }
    pub(super) async fn write(&self, value: Value) -> Result<(), ChannelError> {
        let (done, reply) = oneshot::channel();
        self.commands
            .send((value, done))
            .await
            .map_err(|_| "Gradium dialogue closed")?;
        reply.await?
    }
    pub(super) async fn receive(&mut self) -> Packet {
        self.packets.recv().await.ok_or("Gradium dialogue closed")?
    }
}

async fn pump(
    mut socket: Socket,
    mut input: mpsc::Receiver<Command>,
    output: mpsc::Sender<Packet>,
) {
    // At most one pending frame outside the queue. Continue accepting text
    // under backpressure so a producer cannot deadlock on its own writes.
    let mut pending = None;
    loop {
        tokio::select! {
            command=input.recv()=>{
                let Some((value,reply))=command else {break;};
                let result=wire::write(&mut socket,&value).await;
                let failed=result.is_err();
                if reply.send(result).is_err() || failed {break;}
            }
            packet=wire::receive(&mut socket), if pending.is_none()=>{
                let packet=packet.and_then(|msg|{
                    if msg.get("audio").and_then(Value::as_str).is_some_and(|chunk|chunk.len()>1_048_576){
                        return Err("Gradium dialogue packet too large".into());
                    }
                    Ok(msg)
                });
                pending=Some(packet);
            }
            permit=output.reserve(), if pending.is_some()=>{
                let (Ok(slot),Some(packet))=(permit,pending.take()) else {break;};
                let failed=packet.is_err();
                slot.send(packet);
                if failed {break;}
            }
        }
    }
    drop(tokio::time::timeout(wire::IO_TIMEOUT, socket.close(None)).await);
}
