use super::lock;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub(super) struct Subscribers<C> {
    next: AtomicU64,
    callbacks: Mutex<BTreeMap<u64, C>>,
}
impl<C> Default for Subscribers<C> {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(0),
            callbacks: Mutex::default(),
        }
    }
}
impl<C: Clone + Send + 'static> Subscribers<C> {
    pub(super) fn add(self: &Arc<Self>, callback: C) -> Box<dyn FnOnce() + Send> {
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.callbacks).insert(key, callback);
        let weak = Arc::downgrade(self);
        Box::new(move || {
            if let Some(subs) = weak.upgrade() {
                lock(&subs.callbacks).remove(&key);
            }
        })
    }
    pub(super) fn is_empty(&self) -> bool {
        lock(&self.callbacks).is_empty()
    }
    pub(super) fn snapshot(&self) -> Vec<C> {
        lock(&self.callbacks).values().cloned().collect()
    }
}
