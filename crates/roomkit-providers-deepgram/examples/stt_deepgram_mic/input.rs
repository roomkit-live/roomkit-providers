//! Present either the default microphone or a raw PCM16 file as the same audio stream.
use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioCaptureSource, AudioChunk, CaptureOptions, CaptureSubscribeOptions},
};
use roomkit_providers_local_audio::LocalMicSource;
use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

type Audio = BoxStream<'static, Result<AudioChunk, ChannelError>>;

pub(super) fn audio() -> Result<Audio, ChannelError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => microphone(),
        [flag, path] if flag == "--pcm" => {
            let mut input = std::fs::File::open(path)?;
            Ok(stream::iter(std::iter::from_fn(move || {
                let mut bytes = vec![0; 640];
                match input.read(&mut bytes) {
                    Ok(0) => None,
                    Ok(n) => {
                        bytes.truncate(n);
                        Some(Ok(AudioChunk::new(bytes.into())))
                    }
                    Err(e) => Some(Err(e.into())),
                }
            }))
            .boxed())
        }
        _ => Err("usage: stt_deepgram_mic [--pcm 16khz-mono-s16le.pcm]".into()),
    }
}

fn microphone() -> Result<Audio, ChannelError> {
    let mic = LocalMicSource::new(CaptureOptions::default(), None)?;
    let (send, recv) = tokio::sync::mpsc::channel(128);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = Arc::clone(&overflow);
    let sub = mic.subscribe(
        Arc::new(move |frame| {
            if send.try_send(AudioChunk::new(frame.data.clone())).is_err() {
                lost.store(true, Ordering::Relaxed);
            }
        }),
        CaptureSubscribeOptions::default(),
    )?;
    mic.start()?;
    // The stream owns the subscription and the device until Ctrl+C or consumer cancellation.
    let state = (
        recv,
        mic,
        sub,
        overflow,
        Some(Box::pin(tokio::signal::ctrl_c())),
    );
    Ok(stream::try_unfold(
        state,
        |(mut recv, mic, sub, overflow, mut stop)| async move {
            let next = if let Some(signal) = &mut stop {
                tokio::select! {
                    stopped = signal => {
                        stopped?;
                        mic.stop();
                        sub.unsubscribe();
                        recv.close();
                        stop = None;
                        recv.recv().await
                    }
                    block = recv.recv() => block,
                }
            } else {
                recv.recv().await
            };
            if overflow.load(Ordering::Relaxed) {
                return Err::<_, ChannelError>("audio capture could not keep up".into());
            }
            Ok(next.map(|chunk| (chunk, (recv, mic, sub, overflow, stop))))
        },
    )
    .boxed())
}
