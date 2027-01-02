//! Interoperability probe for local Python SIP tests.
use roomkit::{
    ChannelError,
    voice::{SendDtmfOptions, VoiceAudio, VoiceBackend},
};
use roomkit_providers_rtp::sip::{
    DialOptions, SipDigestAuth, SipVoiceBackend, SipVoiceBackendOptions,
};
use std::{
    env,
    io::{self, Write},
    net::Ipv4Addr,
    path::Path,
    process::Command,
    sync::Arc,
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

mod video;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ChannelError> {
    if env::var_os("ROOMKIT_SIP_PEER").is_some() {
        if env::args().nth(1).as_deref() == Some("video") {
            return timeout(Duration::from_secs(6), video::run()).await?;
        }
        return timeout(Duration::from_secs(6), check()).await?;
    }
    let Some(python) = env::var_os("ROOMKIT_PYTHON") else {
        writeln!(
            io::stderr(),
            "Set ROOMKIT_PYTHON to exercise the Python SIP backend"
        )?;
        return Ok(());
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let status = Command::new(python)
        .current_dir(root)
        .args([
            "-I",
            "-m",
            "pytest",
            "-q",
            "-p",
            "no:cacheprovider",
            "tests/python/voice/test_sip_loopback.py::test_rust_phone",
            "tests/python/voice/test_sip_loopback.py::test_rust_video",
        ])
        .env("ROOMKIT_SIP_PEER", env::current_exe()?)
        .status()?;
    if !status.success() {
        return Err(format!("Python SIP tests failed with {status}").into());
    }
    Ok(())
}

async fn check() -> Result<(), ChannelError> {
    let password = env::var("ROOMKIT_TEST_SIP_PASSWORD").ok();
    let auth_users = password
        .iter()
        .map(|p| ("caller".to_string(), p.clone()))
        .collect();
    let backend = SipVoiceBackend::new(SipVoiceBackendOptions {
        auth_users,
        local_sip_addr: (Ipv4Addr::LOCALHOST, 0).into(),
        ..Default::default()
    });
    let (incoming, mut calls) = mpsc::unbounded_channel();
    let stop = backend.on_call(Arc::new(move |s| drop(incoming.send(s))));
    let (ended, mut ends) = mpsc::unbounded_channel();
    let off = backend.on_call_disconnected(Arc::new(move |s| drop(ended.send(s))));
    let (audio, mut frames) = mpsc::unbounded_channel();
    let _recv = backend.on_audio_received(Arc::new(move |_, pcm| {
        let sent = audio.send(pcm);
        Box::pin(async move {
            sent?;
            Ok(())
        })
    }));
    let (keys, mut digits) = mpsc::unbounded_channel();
    let _keys = backend.on_dtmf_received(Arc::new(move |_, event| drop(keys.send(event))));
    let addr = backend.start().await?;
    writeln!(io::stdout(), "{}", addr.port())?;
    let args = env::args().skip(1).collect::<Vec<_>>();
    let call = if let [port, pt] = args.as_slice() {
        backend
            .dial(
                "sip:peer@127.0.0.1",
                "sip:caller@127.0.0.1",
                (Ipv4Addr::LOCALHOST, port.parse::<u16>()?).into(),
                DialOptions {
                    auth: password.map(|p| SipDigestAuth::new("caller", p)),
                    codec: pt.parse()?,
                    ..Default::default()
                },
            )
            .await?
    } else {
        calls.recv().await.ok_or("no call")?
    };
    let codec = call
        .metadata
        .lock()
        .map_err(|_| "metadata lock poisoned")?
        .get("payload_type")
        .and_then(serde_json::Value::as_u64)
        .ok_or("missing payload type")?;
    let rate = if codec == 9 { 16_000 } else { 8000 };
    for _ in 0..5 {
        let pcm = frames.recv().await.ok_or("no audio")?;
        assert_eq!(pcm.len(), rate / 25);
        assert!((950..=1050).contains(&i16::from_le_bytes(
            *pcm.as_chunks::<2>().0.last().ok_or("truncated sample")?
        )));
    }
    backend
        .send_audio(
            &call,
            VoiceAudio::Bytes((-2000_i16).to_le_bytes().repeat(rate * 12 / 50).into()),
        )
        .await?;
    for digit in "11#".chars() {
        let event = digits.recv().await.ok_or("no digit")?;
        assert_eq!(event.digit, digit.to_string());
        assert!((event.duration_ms - 160.).abs() < 0.001);
        backend.send_dtmf(&call, digit, SendDtmfOptions::default())?;
    }
    writeln!(io::stdout(), "{codec}")?;
    if args.is_empty() {
        ends.recv().await.ok_or("no BYE")?;
    } else {
        tokio::time::sleep(Duration::from_millis(50)).await;
        backend.disconnect(&call).await?;
    }
    backend.close().await?;
    off();
    stop();

    Ok(())
}
