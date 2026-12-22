//! Grafana applies labels to the calling thread. Its rules are a set, so
//! nested scopes must restore the previous value even for identical labels.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, ThreadId};

use crate::{Error, PyroscopeProfiler, Running};

/// Well-known RoomKit labels for [`PyroscopeProfiler::tag_session`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SessionTags<'a> {
    /// Room identifier.
    pub room_id: Option<&'a str>,
    /// Session identifier.
    pub session_id: Option<&'a str>,
    /// Media backend.
    pub backend: Option<&'a str>,
    /// Channel identifier.
    pub channel_id: Option<&'a str>,
}

type Tags = BTreeMap<String, String>;

impl SessionTags<'_> {
    fn entries(self) -> Tags {
        [
            ("room_id", self.room_id),
            ("session_id", self.session_id),
            ("backend", self.backend),
            ("channel_id", self.channel_id),
        ]
        .into_iter()
        .filter_map(|(key, value)| {
            value
                .filter(|v| !v.is_empty())
                .map(|v| (key.to_owned(), v.to_owned()))
        })
        .collect()
    }
}

#[derive(Default)]
pub(crate) struct Labels(Mutex<HashMap<ThreadId, Vec<Arc<Tags>>>>);

impl Labels {
    fn enter(&self, tags: &Arc<Tags>) -> Tags {
        let mut threads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let stack = threads.entry(thread::current().id()).or_default();
        let prior = visible(stack);
        stack.push(Arc::clone(tags));
        prior
    }

    fn leave(&self, tags: &Arc<Tags>) -> (Tags, Tags) {
        let mut threads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let id = thread::current().id();
        let Some(stack) = threads.get_mut(&id) else {
            return (Tags::new(), Tags::new());
        };
        let before = visible(stack);
        stack.retain(|scope| !Arc::ptr_eq(scope, tags));
        let after = visible(stack);
        if stack.is_empty() {
            threads.remove(&id);
        }
        (before, after)
    }
}

fn visible(stack: &[Arc<Tags>]) -> Tags {
    let mut merged = Tags::new();
    for scope in stack {
        merged.extend(scope.as_ref().clone());
    }
    merged
}

fn replace(agent: &Running, before: &Tags, after: &Tags) -> Result<(), Error> {
    let (add, remove) = agent.tag_wrapper();
    for (key, value) in before {
        if after.get(key) != Some(value) {
            remove(key.clone(), value.clone()).map_err(|_| Error::Tag)?;
        }
    }
    for (key, value) in after {
        if before.get(key) != Some(value) {
            add(key.clone(), value.clone()).map_err(|_| Error::Tag)?;
        }
    }
    Ok(())
}

/// A thread-local label scope. Keep it alive only around synchronous work.
#[must_use = "dropping the guard removes the profile labels"]
pub struct TagGuard<'a> {
    scope: Option<(&'a Running, &'a Labels, Arc<Tags>)>,
    // The agent always changes the calling thread's labels.
    thread_bound: PhantomData<Rc<()>>,
}

impl fmt::Debug for TagGuard<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TagGuard").finish_non_exhaustive()
    }
}

impl Drop for TagGuard<'_> {
    fn drop(&mut self) {
        if let Some((agent, labels, tags)) = self.scope.take() {
            let (before, after) = labels.leave(&tags);
            if let Err(error) = replace(agent, &before, &after) {
                tracing::warn!(%error, "could not restore Pyroscope labels");
            }
        }
    }
}

impl PyroscopeProfiler {
    /// Tag CPU samples taken on this thread until the guard drops.
    /// Returns an inert guard when the profiler is stopped.
    ///
    /// # Errors
    /// Returns [`Error::Tag`] if the sampler rejects a label.
    pub fn tag(&self, tags: BTreeMap<String, String>) -> Result<TagGuard<'_>, Error> {
        let mut guard = TagGuard {
            scope: None,
            thread_bound: PhantomData,
        };
        if let Some(agent) = &self.running
            && !tags.is_empty()
        {
            let tags = Arc::new(tags);
            let before = self.labels.enter(&tags);
            let mut after = before.clone();
            after.extend(tags.as_ref().clone());
            guard.scope = Some((agent, &self.labels, tags));
            replace(agent, &before, &after)?;
        }
        Ok(guard)
    }

    /// Tag samples with the supplied non-empty RoomKit identifiers.
    ///
    /// # Errors
    /// Returns [`Error::Tag`] if the sampler rejects a label.
    pub fn tag_session(&self, tags: SessionTags<'_>) -> Result<TagGuard<'_>, Error> {
        self.tag(tags.entries())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_order_drops_preserve_overlapping_scopes() {
        let labels = Labels::default();
        let first = Arc::new(Tags::from([("room_id".to_owned(), "a".to_owned())]));
        let same = Arc::new(first.as_ref().clone());
        let last = Arc::new(Tags::from([("room_id".to_owned(), "b".to_owned())]));
        assert!(labels.enter(&first).is_empty());
        assert_eq!(labels.enter(&same), *first);
        assert_eq!(labels.enter(&last), *first);
        assert_eq!(labels.leave(&same).1, *last);
        assert_eq!(labels.leave(&last).1, *first);
        assert!(labels.leave(&first).1.is_empty());
    }
}
