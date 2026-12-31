//! Where the provider keeps the conversations it can send to: Python's
//! `ConversationReferenceStore`, and the store it keeps in memory unless
//! given one, `InMemoryConversationReferenceStore`.
//!
//! A reference is the Bot Framework's `ConversationReference` as Python's
//! botbuilder serializes it, a JSON object, so that a store of either
//! implementation holds what the other reads.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};

use roomkit::ChannelError;
use serde_json::{Map, Value};

/// A conversation reference: the Bot Framework's `ConversationReference`,
/// as botbuilder serializes it.
pub type Reference = Map<String, Value>;

/// A future of what a store answers, or what it failed with, as Python's
/// store may raise.
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ChannelError>> + Send + 'a>>;

/// The keywords of [`ConversationReferenceStore::save_with_user_info`]:
/// who is at the other end of the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveWithUserInfoOptions {
    /// The sender's Azure AD object id.
    pub aad_id: Option<String>,
    /// The sender's email, as the caller resolved it.
    pub email: Option<String>,
    /// The conversation's type: `"personal"` unless given.
    pub conversation_type: String,
}

impl Default for SaveWithUserInfoOptions {
    fn default() -> Self {
        Self {
            aad_id: None,
            email: None,
            conversation_type: "personal".to_owned(),
        }
    }
}

/// A store of conversation references: Python's
/// `ConversationReferenceStore`.
///
/// Beyond saving and reading a reference, a store keeps who is at the
/// other end of a conversation, as its caller resolved it
/// ([`save_with_user_info`](Self::save_with_user_info)), so that an email
/// is answered without asking the roster again.
pub trait ConversationReferenceStore: Send + Sync {
    /// Keeps `reference` as the conversation `conversation_id`'s, with no
    /// one's identity.
    fn save<'a>(&'a self, conversation_id: &'a str, reference: Reference) -> StoreFuture<'a, ()>;

    /// Keeps `reference` and merges identity fields for the same sender.
    /// When the directory id changes, discard the previous sender's email.
    fn save_with_user_info<'a>(
        &'a self,
        conversation_id: &'a str,
        reference: Reference,
        options: SaveWithUserInfoOptions,
    ) -> StoreFuture<'a, ()>;

    /// The reference of the conversation `conversation_id`, if kept.
    fn get<'a>(&'a self, conversation_id: &'a str) -> StoreFuture<'a, Option<Reference>>;

    /// The email kept for the sender `aad_id` in the conversation
    /// `conversation_id`: none for another sender of the conversation.
    fn get_email_by_sender<'a>(
        &'a self,
        conversation_id: &'a str,
        aad_id: &'a str,
    ) -> StoreFuture<'a, Option<String>>;

    /// The conversation of `email`: an object holding at least its
    /// `conversation_id` and its `reference`.
    fn get_by_email<'a>(&'a self, email: &'a str) -> StoreFuture<'a, Option<Map<String, Value>>>;

    /// Forgets the conversation `conversation_id`.
    fn delete<'a>(&'a self, conversation_id: &'a str) -> StoreFuture<'a, ()>;

    /// Every reference kept, by its conversation's id, in the order the
    /// conversations were first saved.
    fn list_all(&self) -> StoreFuture<'_, Map<String, Value>>;
}

/// Who is at the other end of a conversation, as the store keeps it.
#[derive(Clone, Debug, Default)]
struct Identity {
    aad_id: Option<String>,
    email: Option<String>,
}

/// What the in-memory store holds.
#[derive(Debug, Default)]
struct Kept {
    references: Map<String, Value>,
    identities: HashMap<String, Identity>,
    /// The conversations with an identity, in the order they were first
    /// given one: the order Python's `get_by_email` reads them in.
    identified: Vec<String>,
}

/// The store kept in memory: Python's `InMemoryConversationReferenceStore`,
/// for tests and a bot of a single process.
#[derive(Debug, Default)]
pub struct InMemoryConversationReferenceStore {
    kept: Mutex<Kept>,
}

impl InMemoryConversationReferenceStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ConversationReferenceStore for InMemoryConversationReferenceStore {
    fn save<'a>(&'a self, conversation_id: &'a str, reference: Reference) -> StoreFuture<'a, ()> {
        let mut kept = self.kept();
        kept.references
            .insert(conversation_id.to_owned(), Value::Object(reference));
        Box::pin(async { Ok(()) })
    }

    fn save_with_user_info<'a>(
        &'a self,
        conversation_id: &'a str,
        reference: Reference,
        options: SaveWithUserInfoOptions,
    ) -> StoreFuture<'a, ()> {
        let mut kept = self.kept();
        kept.references
            .insert(conversation_id.to_owned(), Value::Object(reference));
        if !kept.identities.contains_key(conversation_id) {
            kept.identified.push(conversation_id.to_owned());
        }
        let known = kept
            .identities
            .entry(conversation_id.to_owned())
            .or_default();
        if let Some(id) = options.aad_id {
            if known
                .aad_id
                .as_ref()
                .is_some_and(|previous| *previous != id)
            {
                known.email = None;
            }
            known.aad_id = Some(id);
        }
        if options.email.is_some() {
            known.email = options.email;
        }
        Box::pin(async { Ok(()) })
    }

    fn get<'a>(&'a self, conversation_id: &'a str) -> StoreFuture<'a, Option<Reference>> {
        let kept = self.kept();
        let found = kept
            .references
            .get(conversation_id)
            .and_then(Value::as_object);
        let found = found.cloned();
        Box::pin(async move { Ok(found) })
    }

    fn get_email_by_sender<'a>(
        &'a self,
        conversation_id: &'a str,
        aad_id: &'a str,
    ) -> StoreFuture<'a, Option<String>> {
        let found = self.kept().identities.get(conversation_id).cloned();
        let email = found
            .filter(|identity| identity.aad_id.as_deref() == Some(aad_id))
            .and_then(|identity| identity.email);
        Box::pin(async move { Ok(email) })
    }

    fn get_by_email<'a>(&'a self, email: &'a str) -> StoreFuture<'a, Option<Map<String, Value>>> {
        let kept = self.kept();
        let found = kept.identified.iter().find(|conversation_id| {
            kept.identities
                .get(*conversation_id)
                .is_some_and(|identity| identity.email.as_deref() == Some(email))
        });
        let answer = found.map(|conversation_id| {
            let reference = kept.references.get(conversation_id).cloned();
            let mut answer = Map::new();
            answer.insert(
                "conversation_id".to_owned(),
                Value::from(conversation_id.clone()),
            );
            answer.insert("reference".to_owned(), reference.unwrap_or(Value::Null));
            answer
        });
        Box::pin(async move { Ok(answer) })
    }

    fn delete<'a>(&'a self, conversation_id: &'a str) -> StoreFuture<'a, ()> {
        let mut kept = self.kept();
        kept.references.shift_remove(conversation_id);
        if kept.identities.remove(conversation_id).is_some() {
            kept.identified.retain(|kept_id| kept_id != conversation_id);
        }
        Box::pin(async { Ok(()) })
    }

    fn list_all(&self) -> StoreFuture<'_, Map<String, Value>> {
        let all = self.kept().references.clone();
        Box::pin(async move { Ok(all) })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn reference(id: &str) -> Reference {
        let Value::Object(reference) = json!({"conversation": {"id": id}}) else {
            unreachable!()
        };
        reference
    }

    fn identity(aad_id: Option<&str>, email: Option<&str>) -> SaveWithUserInfoOptions {
        SaveWithUserInfoOptions {
            aad_id: aad_id.map(str::to_owned),
            email: email.map(str::to_owned),
            ..SaveWithUserInfoOptions::default()
        }
    }

    #[tokio::test]
    async fn the_references_keep_the_order_they_were_first_saved_in() {
        let store = InMemoryConversationReferenceStore::new();
        for id in ["b", "a", "b"] {
            store.save(id, reference(id)).await.unwrap();
        }
        let all = store.list_all().await.unwrap();
        assert_eq!(all.keys().collect::<Vec<_>>(), ["b", "a"]);
        store.delete("b").await.unwrap();
        assert!(store.get("b").await.unwrap().is_none());
        assert_eq!(store.get("a").await.unwrap(), Some(reference("a")));
    }

    #[tokio::test]
    async fn another_sender_cannot_inherit_the_previous_email() {
        let store = InMemoryConversationReferenceStore::new();
        let save = |id, email| {
            store.save_with_user_info("group", reference("group"), identity(Some(id), email))
        };
        save("one", Some("one@example.org")).await.unwrap();
        save("one", None).await.unwrap();
        let first = store.get_email_by_sender("group", "one").await.unwrap();
        assert_eq!(first.as_deref(), Some("one@example.org"));

        save("two", None).await.unwrap();
        let second = store.get_email_by_sender("group", "two").await.unwrap();
        assert_eq!(second, None);
        assert_eq!(store.get_by_email("one@example.org").await.unwrap(), None);
        save("two", Some("two@example.org")).await.unwrap();
        let resolved = store.get_email_by_sender("group", "two").await.unwrap();
        assert_eq!(resolved.as_deref(), Some("two@example.org"));
    }

    // A follow-up activity that lacks the email keeps the one known; an
    // email is answered for its sender alone.
    #[tokio::test]
    async fn an_identity_is_merged_and_read_for_its_sender() {
        let store = InMemoryConversationReferenceStore::new();
        let saved = |aad_id, email| {
            store.save_with_user_info("c1", reference("c1"), identity(aad_id, email))
        };
        saved(Some("aad-1"), Some("alice@example.com"))
            .await
            .unwrap();
        saved(None, None).await.unwrap();
        let email = store.get_email_by_sender("c1", "aad-1").await.unwrap();
        assert_eq!(email.as_deref(), Some("alice@example.com"));
        assert!(
            store
                .get_email_by_sender("c1", "aad-2")
                .await
                .unwrap()
                .is_none()
        );
        let found = store
            .get_by_email("alice@example.com")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            Value::Object(found),
            json!({"conversation_id": "c1", "reference": {"conversation": {"id": "c1"}}})
        );
        store.delete("c1").await.unwrap();
        assert!(
            store
                .get_by_email("alice@example.com")
                .await
                .unwrap()
                .is_none()
        );
    }
}
