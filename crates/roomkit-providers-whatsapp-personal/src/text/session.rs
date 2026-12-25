//! Messaging operations on a public session, including one-shot outbound sends.
use super::{ButtonAction, IncomingText, PendingMedia, PendingText, Request};
use crate::{Command, Error, Session, address::destination};

impl Session {
    /// Take the next received text, if any.
    ///
    /// # Errors
    /// Returns an error if the inbox is unavailable.
    pub fn read_text(&self) -> Result<Option<IncomingText>, Error> {
        if self.state() == "reconnecting" {
            return Ok(None);
        }
        self.messaging()?.read()
    }

    /// Download one recently read group photo or voice note through this session.
    ///
    /// # Errors
    /// Returns an error for an unknown attachment or unavailable service.
    pub fn download_group_media(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> Result<PendingMedia, Error> {
        self.messaging()?.download(false, chat, sender, id, kind)
    }

    /// Download a recently read incoming one-to-one attachment after authorizing the sender.
    ///
    /// # Errors
    /// Returns an error for an unknown attachment or unavailable service.
    pub fn download_private_media(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> Result<PendingMedia, Error> {
        self.messaging()?.download(true, chat, sender, id, kind)
    }

    /// Submit a message to the running text service.
    ///
    /// # Errors
    /// Returns an error if the recipient or body is invalid or the outbox is unavailable.
    pub fn send_text(&self, to: &str, body: String) -> Result<PendingText, Error> {
        self.messaging()?.submit(to, body)
    }

    /// Encode and send up to 120 seconds of mono PCM16LE as a private voice note.
    /// Supported sample rates in Hz are 8000, 12000, 16000, 24000 and 48000.
    ///
    /// # Errors
    /// Returns an error for invalid audio, a non-user address or an unavailable session.
    pub fn send_voice_note(
        &self,
        to: &str,
        pcm: &[u8],
        sample_rate: u32,
    ) -> Result<PendingText, Error> {
        self.messaging()?.voice_note(to, pcm, sample_rate)
    }

    /// Start or stop the recording indicator for a private chat.
    ///
    /// # Errors
    /// Returns an error for a non-user address or an unavailable session.
    pub fn send_recording(&self, to: &str, is_recording: bool) -> Result<PendingText, Error> {
        self.messaging()?.send_recording(to, is_recording)
    }

    /// Reply in place to a recent group text read from this session.
    /// Use the original chat, raw sender JID and message ID from [`IncomingText`].
    ///
    /// # Errors
    /// Returns an error for an unknown quote, empty reply or unavailable service.
    pub fn reply_text(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        body: String,
    ) -> Result<PendingText, Error> {
        self.messaging()?.reply(chat, sender, id, body)
    }

    /// Send a direct message with up to three (label, callback data) reply buttons.
    ///
    /// # Errors
    /// Returns an error for an invalid address, invalid buttons or an unavailable text session.
    pub fn send_buttons(
        &self,
        to: &str,
        body: String,
        buttons: Vec<(String, String)>,
    ) -> Result<PendingText, Error> {
        self.send_card(
            to,
            body,
            buttons
                .into_iter()
                .map(|(label, data)| (label, ButtonAction::Reply(data)))
                .collect(),
        )
    }

    /// Send one direct message with up to three reply or web link buttons.
    ///
    /// # Errors
    /// Returns an error for an invalid recipient, action or unavailable session.
    pub fn send_card(
        &self,
        to: &str,
        body: String,
        buttons: Vec<(String, ButtonAction)>,
    ) -> Result<PendingText, Error> {
        self.messaging()?.buttons(to, body, buttons)
    }

    /// Send a composing or paused chat state. A successful local write
    /// returns `("sent", None)` without waiting for a message acknowledgement.
    ///
    /// # Errors
    /// Returns an error for an invalid recipient or unavailable text session.
    pub fn send_typing(&self, to: &str, is_typing: bool) -> Result<PendingText, Error> {
        self.messaging()?.send_typing(to, is_typing)
    }

    /// Mark one incoming message read from this session as read by the account.
    /// Pass the original chat, raw sender JID and message ID from [`IncomingText`].
    /// The sender sees it only if the account's privacy settings allow it.
    /// A successful local write returns `("sent", None)`.
    ///
    /// # Errors
    /// Returns an error for an unknown message or unavailable text session.
    pub fn mark_read(&self, chat: &str, sender: &str, id: &str) -> Result<PendingText, Error> {
        self.messaging()?.mark_read(chat, sender, id)
    }

    /// Ask one single-choice question in the linked account's own chat.
    ///
    /// # Errors
    /// Returns an error for invalid options or an unavailable self-chat.
    pub fn send_self_poll(
        &self,
        question: String,
        choices: Vec<String>,
    ) -> Result<PendingText, Error> {
        self.messaging()?.self_poll(question, choices)
    }

    /// React to a recent group text read from this session. An empty emoji removes it.
    ///
    /// # Errors
    /// Returns an error for an unknown message, invalid reaction or unavailable service.
    pub fn react_to_group(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        self.messaging()?.react_to_group(chat, sender, id, emoji)
    }

    /// React to a recently read, live inbound private message. An empty emoji removes it.
    ///
    /// # Errors
    /// Returns an error for an unknown message, invalid reaction or unavailable service.
    pub fn react_to_private(
        &self,
        chat: &str,
        sender: &str,
        id: &str,
        emoji: String,
    ) -> Result<PendingText, Error> {
        self.messaging()?.react_to_private(chat, sender, id, emoji)
    }

    /// React to a message in the linked account's own chat.
    ///
    /// # Errors
    /// Returns an error for an invalid target or an unavailable self-chat.
    pub fn react_to_self(&self, id: &str, emoji: String) -> Result<PendingText, Error> {
        self.messaging()?.react(id, emoji)
    }

    // An outbound-only operation on an ordinary restored session. No
    // subscription to Event::Messages and no long-lived text service.
    /// Send one private text without subscribing to incoming messages.
    ///
    /// # Errors
    /// Returns an error if the number or body is invalid or the line is unavailable.
    pub fn send_text_once(&self, number: &str, body: String) -> Result<PendingText, Error> {
        let peer = destination(number).ok_or(Error::Invalid("Expected E.164"))?;
        let (request, pending) = Request::new(peer, body)?;
        self.send(Command::SendText(request))?;
        Ok(pending)
    }
}
