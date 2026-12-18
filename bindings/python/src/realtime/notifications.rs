//! Ordered delivery from a native voice session to its asyncio receiver.
use roomkit::voice::{VoiceFuture, VoiceSessionState};
use roomkit_realtime::{RealtimeToolArguments, RealtimeVoiceProvider};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::Notify;

// Audio is already PCM. Only the other notifications need a JSON representation.
type Notification = (String, Vec<u8>);

const CAPACITY: usize = 64;
// Synchronous errors cannot wait for Python. Keep them in the same FIFO, with
// extra room for a burst, one overflow notice and the terminal error.
const ERROR_LIMIT: usize = CAPACITY + 8;

#[derive(Default)]
struct Queue {
    items: VecDeque<Notification>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct Notifications {
    queue: Mutex<Queue>,
    ready: Notify,
    space: Notify,
}

impl Notifications {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // One dispatcher and one asyncio consumer per session. Register before
    // examining the queue so a concurrent close wakes either side.
    async fn push(&self, item: Notification) {
        loop {
            let space = self.space.notified();
            {
                let mut queue = self.lock();
                if queue.closed {
                    // Local hangup stops Python before the final billing callback.
                    return;
                }
                if queue.items.len() < CAPACITY {
                    queue.items.push_back(item);
                    self.ready.notify_one();
                    return;
                }
            }
            space.await;
        }
    }

    fn error(&self, code: &str, message: &str, ended: bool) {
        let mut queue = self.lock();
        if queue.closed {
            return;
        }
        let event = if ended || queue.items.len() < ERROR_LIMIT {
            json!(["error", code, message, ended])
        } else if queue.items.len() == ERROR_LIMIT {
            json!([
                "error",
                "notification_overflow",
                "Additional realtime errors could not be delivered.",
                false
            ])
        } else {
            return;
        };
        queue.items.push_back((event.to_string(), Vec::new()));
        if ended {
            queue.closed = true;
            self.space.notify_waiters();
            self.ready.notify_waiters();
        } else {
            self.ready.notify_one();
        }
    }

    pub(super) async fn next(&self) -> Option<Notification> {
        loop {
            let ready = self.ready.notified();
            {
                let mut queue = self.lock();
                if let Some(item) = queue.items.pop_front() {
                    if queue.items.len() < CAPACITY {
                        self.space.notify_one();
                    }
                    return Some(item);
                }
                if queue.closed {
                    return None;
                }
            }
            ready.await;
        }
    }

    pub(super) fn close(&self) {
        self.lock().closed = true;
        self.space.notify_waiters();
        self.ready.notify_waiters();
    }
}

fn notify(queue: &Arc<Notifications>, value: Value, pcm: Vec<u8>) -> VoiceFuture<'static> {
    let queue = Arc::clone(queue);
    Box::pin(async move {
        queue.push((value.to_string(), pcm)).await;
        Ok(())
    })
}

pub(super) fn subscribe(p: &dyn RealtimeVoiceProvider) -> Arc<Notifications> {
    let events = Arc::new(Notifications::default());
    macro_rules! callback {
        ($method:ident, || $value:expr) => {{
            let queue = Arc::clone(&events);
            p.$method(Arc::new(move |_| notify(&queue, $value, Vec::new())));
        }};
        ($method:ident, |$($arg:ident),*| $value:expr) => {{
            let queue = Arc::clone(&events);
            p.$method(Arc::new(move |_, $($arg),*| notify(&queue, $value, Vec::new())));
        }};
    }
    let audio = Arc::clone(&events);
    p.on_audio(Arc::new(move |_, data| {
        notify(&audio, json!(["audio"]), data.to_vec())
    }));
    callback!(on_speech_start, || json!(["speech_start"]));
    callback!(on_speech_end, || json!(["speech_end"]));
    callback!(on_response_start, || json!(["response_start"]));
    callback!(on_response_end, || json!(["response_end"]));
    callback!(on_transcription, |text, role, done| json!([
        "transcription",
        text,
        role,
        done
    ]));
    callback!(on_delegation, |id, target| json!([
        "delegation",
        id,
        target
    ]));
    callback!(on_usage, |usage| json!(["usage", usage]));
    callback!(on_tool_call_cancelled, |ids| json!(["cancelled", ids]));
    callback!(on_tool_call, |id, name, args| match args {
        RealtimeToolArguments::Object(obj) => json!(["tool", id, name, obj, false]),
        RealtimeToolArguments::Text(text) => json!(["tool", id, name, text, false]),
        RealtimeToolArguments::Cut(text) => json!(["tool", id, name, text, true]),
    });
    let errors = Arc::clone(&events);
    p.on_error(Arc::new(move |s, code, message| {
        let ended = s.state() == VoiceSessionState::Ended;
        errors.error(&code, &message, ended);
    }));
    events
}
