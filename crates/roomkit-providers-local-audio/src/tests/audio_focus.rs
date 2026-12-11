//! The audio focus a local transport holds for each session it opens (RFC §12.13).
use super::{mock_devices, named_session};
use crate::{LocalAudioBackend, LocalAudioOptions, Observers, Running};
use roomkit::{
    ChannelError,
    voice::{
        AudioFocus, AudioFocusOptions, DuckingCall, MockDuckingProvider,
        MockDuckingProviderOptions, VoiceBackend,
    },
};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::time::{Duration, sleep, timeout};

const LOWER: DuckingCall = DuckingCall::Lower {
    level_db: -15.0,
    fade_ms: 300,
};
const RESTORE: DuckingCall = DuckingCall::Restore { fade_ms: 300 };

fn focused() -> (LocalAudioBackend, AudioFocus, Arc<MockDuckingProvider>) {
    focused_on(Arc::new(MockDuckingProvider::default()))
}

fn focused_on(
    provider: Arc<MockDuckingProvider>,
) -> (LocalAudioBackend, AudioFocus, Arc<MockDuckingProvider>) {
    let focus = AudioFocus::new(
        Arc::<MockDuckingProvider>::clone(&provider),
        AudioFocusOptions::default(),
    );
    let mut backend = LocalAudioBackend::new(LocalAudioOptions {
        audio_focus: Some(focus.clone()),
        ..LocalAudioOptions::default()
    })
    .unwrap();
    backend.open = mock_devices;
    (backend, focus, provider)
}

async fn accept(backend: &LocalAudioBackend, id: &str) -> Result<(), ChannelError> {
    backend.accept_shared(named_session(id), Arc::new(())).await
}

/// Opens the devices only once the others are lowered.
fn open_once_lowered(
    options: &LocalAudioOptions,
    observers: Arc<Observers>,
) -> Result<Running, ChannelError> {
    if !options
        .audio_focus
        .as_ref()
        .is_some_and(AudioFocus::lowered)
    {
        return Err("capture started before the others were lowered".into());
    }
    mock_devices(options, observers)
}

#[tokio::test]
async fn a_session_holds_the_focus_from_its_accept_to_its_disconnect() {
    let (backend, focus, provider) = focused();
    accept(&backend, "call").await.unwrap();
    assert_eq!(focus.holders(), ["call"]);
    assert!(focus.lowered());

    backend.disconnect(&named_session("call")).await.unwrap();
    assert_eq!(focus.holders(), Vec::<String>::new());
    assert_eq!(provider.calls(), [LOWER, RESTORE]);
    backend.close().await.unwrap();
}

#[tokio::test]
async fn the_others_are_lowered_before_capture_starts() {
    let (mut backend, focus, _) = focused();
    backend.open = open_once_lowered;
    accept(&backend, "call").await.unwrap();
    assert!(focus.lowered());
    backend.close().await.unwrap();
}

#[tokio::test]
async fn a_failed_opening_holds_nothing() {
    let (mut backend, focus, provider) = focused();
    backend.open = |_, _| Err("cannot start speaker".into());
    assert!(accept(&backend, "call").await.is_err());
    assert_eq!(focus.holders(), Vec::<String>::new());
    assert_eq!(provider.calls(), [LOWER, RESTORE]);
}

#[tokio::test]
async fn a_failed_opening_keeps_the_others_lowered_for_the_wake_word() {
    let (mut backend, focus, provider) = focused();
    assert!(focus.request("wake-word").await);
    backend.open = |_, _| Err("cannot start speaker".into());
    assert!(accept(&backend, "call").await.is_err());
    assert_eq!(focus.holders(), ["wake-word"]);
    assert!(focus.lowered());

    focus.abandon("wake-word").await;
    assert_eq!(provider.calls(), [LOWER, RESTORE]);
}

#[tokio::test]
async fn a_failed_second_opening_keeps_the_open_session_s_hold() {
    let (backend, focus, provider) = focused();
    accept(&backend, "call").await.unwrap();
    assert!(accept(&backend, "call").await.is_err());
    assert_eq!(focus.holders(), ["call"]);
    assert_eq!(provider.calls(), [LOWER]);

    backend.disconnect(&named_session("call")).await.unwrap();
    assert_eq!(provider.calls(), [LOWER, RESTORE]);
}

#[tokio::test]
async fn close_releases_every_session_still_open() {
    let (backend, focus, provider) = focused();
    accept(&backend, "first").await.unwrap();
    accept(&backend, "second").await.unwrap();
    assert_eq!(focus.holders(), ["first", "second"]);

    backend.close().await.unwrap();
    assert_eq!(focus.holders(), Vec::<String>::new());
    // The focus is the application's: the transport's close leaves it open.
    assert_eq!(provider.calls(), [LOWER, RESTORE]);
}

#[tokio::test]
async fn a_failed_lowering_fails_no_session() {
    let provider = Arc::new(MockDuckingProvider::new(MockDuckingProviderOptions {
        fail_lower: true,
        ..MockDuckingProviderOptions::default()
    }));
    let (backend, focus, _) = focused_on(provider);
    accept(&backend, "call").await.unwrap();
    assert!(!focus.lowered());
    assert_eq!(focus.error().as_deref(), Some("mock lowering refused"));
    backend.close().await.unwrap();
}

#[tokio::test]
async fn no_focus_lowers_nothing_by_default() {
    let mut backend = LocalAudioBackend::new(LocalAudioOptions::default()).unwrap();
    backend.open = mock_devices;
    assert!(backend.options.audio_focus.is_none());
    accept(&backend, "call").await.unwrap();
    backend.close().await.unwrap();
}

/// An opening that waits until the test lets it go on.
static OPENING: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
static OPENED: AtomicBool = AtomicBool::new(false);

fn open_when_let_go(
    options: &LocalAudioOptions,
    observers: Arc<Observers>,
) -> Result<Running, ChannelError> {
    OPENED.store(true, Ordering::SeqCst);
    let (gate, let_go) = &OPENING;
    let mut go = gate.lock().unwrap();
    while !*go {
        go = let_go.wait(go).unwrap();
    }
    mock_devices(options, observers)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accept_dropped_while_opening_holds_nothing() {
    let (mut backend, focus, provider) = focused();
    backend.open = open_when_let_go;
    let backend = Arc::new(backend);
    let accepting = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { accept(&backend, "call").await }
    });
    timeout(Duration::from_secs(2), async {
        while !OPENED.load(Ordering::SeqCst) {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    accepting.abort();
    drop(accepting.await);
    {
        let (gate, let_go) = &OPENING;
        *gate.lock().unwrap() = true;
        let_go.notify_all();
    }
    timeout(Duration::from_secs(2), async {
        while provider.calls().len() < 2 {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(focus.holders(), Vec::<String>::new());
    assert_eq!(provider.calls(), [LOWER, RESTORE]);
}
