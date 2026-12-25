//! Media stays encrypted until the host explicitly requests a recent attachment.
use std::{
    io::{Cursor, ErrorKind},
    sync::{Arc, Mutex},
    time::Duration,
};
use symphonia::core::{
    codecs::CODEC_TYPE_OPUS,
    errors::Error as DecodeError,
    formats::{FormatOptions, FormatReader},
    io::{MediaSourceStream, MediaSourceStreamOptions},
};
use tokio::{sync::oneshot, time::timeout};
use whatsapp_rust::{
    download::{DownloadLimits, DownloadParams, Downloadable},
    prelude::Client,
    waproto::whatsapp::Message,
};

use super::{Endpoint, IncomingText};
use crate::Error;

const PHOTO_LIMIT: u64 = 8 << 20;
const VOICE_LIMIT: u64 = 4 << 20;
const SECONDS: u32 = 120;

pub(super) struct Media {
    kind: &'static str,
    params: DownloadParams,
}

impl Media {
    pub(super) fn parse(msg: &Message) -> Option<(Self, String)> {
        if msg.view_once_message.is_set()
            || msg.view_once_message_v2.is_set()
            || msg.view_once_message_v2_extension.is_set()
            || msg.conversation.is_some()
            || msg.extended_text_message.is_set()
        {
            return None;
        }
        let (kind, file, caption, limit): (_, &dyn Downloadable, _, _) =
            match (msg.image_message.as_option(), msg.audio_message.as_option()) {
                (Some(photo), None)
                    if !photo.view_once.unwrap_or(false)
                        && photo.mimetype.as_deref() == Some("image/jpeg")
                        && photo.static_url.is_none() =>
                {
                    (
                        "photo",
                        photo,
                        photo.caption.as_deref().unwrap_or_default(),
                        PHOTO_LIMIT,
                    )
                }
                (None, Some(voice))
                    if !voice.view_once.unwrap_or(false)
                        && voice.ptt == Some(true)
                        && voice.seconds.unwrap_or_default() <= SECONDS
                        && voice.mimetype.as_deref()?.split(';').next()? == "audio/ogg" =>
                {
                    ("voice", voice, "", VOICE_LIMIT)
                }
                _ => return None,
            };
        let path = file.direct_path()?;
        let size = file.file_length()?;
        if !path.starts_with('/')
            || path.starts_with("//")
            || path.len() > 4096
            || path.contains(['\\', '#'])
            || path.chars().any(char::is_control)
            || !(1..=limit).contains(&size)
            || caption.chars().count() > 4096
        {
            return None;
        }
        // Never use a sender-supplied URL, thumbnail, or embedded quoted file.
        let params = DownloadParams::encrypted(
            path,
            file.media_key()?,
            file.file_sha256()?,
            file.file_enc_sha256()?,
            size,
            file.app_info(),
        )
        .ok()?;
        Some((Self { kind, params }, caption.to_owned()))
    }

    async fn fetch(&self, client: &Arc<Client>, account: &str) -> Option<Vec<u8>> {
        if !crate::ready_for(client, account) {
            return None;
        }
        let size = self.params.file_length()?;
        let limits = DownloadLimits::new(size + 32, size);
        let bytes = client.download(&self.params, limits).await.ok()?;
        if !crate::ready_for(client, account) || bytes.len() as u64 != size {
            return None;
        }
        if self.kind == "photo" {
            return bytes.starts_with(&[0xff, 0xd8, 0xff]).then_some(bytes);
        }
        tokio::task::spawn_blocking(move || decode_note(bytes))
            .await
            .ok()?
    }
}

// Produce signed 16-bit little-endian mono PCM. Bound actual decoded samples
// independently of the sender's duration and the Ogg granule positions.
pub(super) fn decode_note(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let stream = MediaSourceStream::new(
        Box::new(Cursor::new(bytes)),
        MediaSourceStreamOptions::default(),
    );
    let mut reader = symphonia::default::formats::OggReader::try_new(
        stream,
        &FormatOptions {
            enable_gapless: true,
            ..FormatOptions::default()
        },
    )
    .ok()?;
    let [track] = reader.tracks() else {
        return None;
    };
    if track.codec_params.codec != CODEC_TYPE_OPUS || track.codec_params.channels?.count() > 2 {
        return None;
    }
    let id = track.id;
    let mut pre_skip = track.codec_params.delay.unwrap_or_default() as usize / 3;
    let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).ok()?;
    let mut frame = [0i16; 1920];
    let mut pcm = Vec::new();
    let mut samples = 0;
    loop {
        let packet = match reader.next_packet() {
            Ok(packet) if packet.track_id() == id && !packet.data.is_empty() => packet,
            Err(DecodeError::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => break,
            _ => return None,
        };
        let n = decoder.decode(&packet.data, &mut frame, false).ok()?;
        samples += n;
        if n == 0 || samples > SECONDS as usize * 16000 + 1920 {
            return None;
        }
        // Opus timestamps and gapless trims are always expressed at 48 kHz.
        // Some encoders express the initial delay only in OpusHead.
        let start = (packet.trim_start() as usize / 3).max(pre_skip.min(n));
        pre_skip = pre_skip.saturating_sub(n);
        let end = n.checked_sub(packet.trim_end() as usize / 3)?;
        pcm.extend(frame.get(start..end)?.iter().flat_map(|s| s.to_le_bytes()));
    }
    (!pcm.is_empty() && pcm.len() <= SECONDS as usize * 32000).then_some(pcm)
}

impl IncomingText {
    /// A live attachment kind (`photo` or `voice`) without its download keys.
    pub fn media_kind(&self) -> Option<&'static str> {
        self.media.as_ref().map(|item| item.kind)
    }
}

pub(super) struct Request {
    media: Arc<Media>,
    reply: oneshot::Sender<Option<Vec<u8>>>,
}

impl Request {
    pub(super) async fn run(mut self, client: &Arc<Client>, account: &str) {
        tokio::select! {
            biased;
            () = self.reply.closed() => {},
            result = timeout(Duration::from_secs(30), self.media.fetch(client, account)) => {
                drop(self.reply.send(result.ok().flatten()));
            }
        }
    }
}

/// Poll for a JPEG or mono 16 kHz PCM16LE voice note. Drop to cancel.
pub struct PendingMedia(Mutex<oneshot::Receiver<Option<Vec<u8>>>>);

impl std::fmt::Debug for PendingMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingMedia").finish_non_exhaustive()
    }
}

impl PendingMedia {
    /// Take the verified bytes once available.
    ///
    /// # Errors
    /// Returns an error if the session closed or the download or decoding failed.
    pub fn poll(&self) -> Result<Option<Vec<u8>>, Error> {
        match self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv()
        {
            Ok(Some(data)) => Ok(Some(data)),
            Err(oneshot::error::TryRecvError::Empty) => Ok(None),
            _ => Err(Error::Unavailable("WhatsApp media unavailable")),
        }
    }

    /// Stop waiting for this download.
    pub fn cancel(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .close();
    }
}

impl Endpoint {
    pub(crate) fn download(
        &self,
        private: bool,
        chat: &str,
        sender: &str,
        id: &str,
        kind: &str,
    ) -> Result<PendingMedia, Error> {
        let recent = if private {
            &self.private_media
        } else {
            &self.quotes
        };
        let media = recent
            .find(chat, sender, id)
            .and_then(|quote| quote.media)
            .filter(|media| media.kind == kind)
            .ok_or(Error::Invalid("Unknown WhatsApp attachment"))?;
        let (reply, result) = oneshot::channel();
        self.downloads
            .try_send(Request { media, reply })
            .map_err(|_| Error::Unavailable("WhatsApp media queue unavailable"))?;
        Ok(PendingMedia(Mutex::new(result)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{
        TextOptions,
        inbox::incoming,
        open,
        tests::{direct, received},
    };
    use whatsapp_rust::{
        prelude::{Jid, MessageBuilderExt},
        proto_helpers::build_quote_context,
        test_support::CallFixture,
    };

    fn photo() -> Message {
        let mut msg = Message::default();
        let image = msg.image_message.get_or_insert_default();
        image.mimetype = Some("image/jpeg".into());
        image.caption = Some("Matcha, regarde".into());
        image.file_length = Some(120);
        image.direct_path = Some("/v/file.enc".into());
        image.media_key = Some(vec![7; 32]);
        image.file_sha256 = Some(vec![2; 32]);
        image.file_enc_sha256 = Some(vec![5; 32]);
        msg
    }

    #[test]
    fn no_implicit_private_offline_view_once_oversize_or_unverified_attachments() {
        let (_, svc) = open(TextOptions {
            groups: true,
            group_media: true,
            ..TextOptions::default()
        });
        let mut info = direct();
        assert!(incoming(&received(info.clone(), photo()), &svc.inbox).is_none());
        info.source.chat = Jid::group("123-456");
        info.source.is_group = true;
        let (_, plain) = open(TextOptions {
            groups: true,
            ..TextOptions::default()
        });
        assert!(incoming(&received(info.clone(), photo()), &plain.inbox).is_none());
        info.is_offline = true;
        assert!(incoming(&received(info, photo()), &svc.inbox).is_none());
        let mut msg = photo();
        msg.image_message.get_or_insert_default().view_once = Some(true);
        assert!(Media::parse(&msg).is_none());
        let mut msg = photo();
        msg.image_message.get_or_insert_default().file_length = Some(PHOTO_LIMIT + 1);
        assert!(Media::parse(&msg).is_none());
        let mut msg = photo();
        msg.image_message.get_or_insert_default().media_key = None;
        assert!(Media::parse(&msg).is_none());
        let mut msg = photo();
        msg.image_message.get_or_insert_default().direct_path = Some("https://example.test".into());
        assert!(Media::parse(&msg).is_none());
    }

    #[test]
    fn private_media_is_live_opt_in_and_bound_to_its_inbox() {
        let (endpoint, service) = open(TextOptions {
            private_media: true,
            ..TextOptions::default()
        });
        let mut info = direct();
        info.is_offline = true;
        assert!(incoming(&received(info.clone(), photo()), &service.inbox).is_none());
        let (_, forgiving) = open(TextOptions {
            private_media: true,
            offline_grace: Duration::from_secs(60),
            ..TextOptions::default()
        });
        assert!(incoming(&received(info.clone(), photo()), &forgiving.inbox).is_none());
        let mut recent = info.clone();
        recent.timestamp = whatsapp_rust::wacore::time::now_utc();
        assert!(incoming(&received(recent, photo()), &forgiving.inbox).is_some());
        info.is_offline = false;
        let mut disappearing = Message::default();
        disappearing
            .ephemeral_message
            .get_or_insert_default()
            .message = photo().into();
        assert!(incoming(&received(info.clone(), disappearing), &service.inbox).is_none());
        let mut msg = photo();
        msg.image_message.get_or_insert_default().caption = None;
        let text = incoming(&received(info, msg), &service.inbox).unwrap();
        assert_eq!(text.body, "");
        assert_eq!(text.media_kind(), Some("photo"));
        service.inbox.incoming.try_send(text).unwrap();
        let item = endpoint.read().unwrap().unwrap();
        let chat = &item.chat_jid;
        let who = &item.raw_jid;
        let id = &item.message_id;
        assert!(endpoint.quotes.find(chat, who, id).is_none());
        assert!(
            endpoint
                .react_to_private(chat, who, id, "👀".into())
                .is_ok()
        );
        assert!(endpoint.download(false, chat, who, id, "photo").is_err());
        assert!(
            endpoint
                .download(true, chat, "123@lid", id, "photo")
                .is_err()
        );
        assert!(
            endpoint
                .download(true, "123@lid", who, id, "photo")
                .is_err()
        );
        assert!(
            endpoint
                .download(true, chat, who, "other", "photo")
                .is_err()
        );
        assert!(endpoint.download(true, chat, who, id, "voice").is_err());
        assert!(service.downloads.is_empty());
        let pending = endpoint.download(true, chat, who, id, "photo").unwrap();
        pending.cancel();
        assert!(service.downloads.try_recv().unwrap().reply.is_closed());
    }

    #[tokio::test]
    async fn only_a_matching_recent_message_can_start_a_download() {
        let fixture = CallFixture::new().await.unwrap();
        let (endpoint, service) = open(TextOptions {
            groups: true,
            group_media: true,
            ..TextOptions::default()
        });
        service.register(fixture.client());
        let mut info = direct();
        info.source.chat = Jid::group("123-456");
        info.source.is_group = true;
        service
            .inbox
            .group_replies
            .remember(&info.source.chat, "ack");
        let own = "15550002222@s.whatsapp.net";
        let mut msg = photo();
        msg.image_message
            .get_or_insert_default()
            .context_info
            .get_or_insert_default()
            .mentioned_jid
            .push(own.into());
        let text = incoming(&received(info.clone(), msg), &service.inbox).unwrap();
        assert!(text.group_context.mentions_self);
        assert_eq!(text.body, "Matcha, regarde");
        assert_eq!(text.media_kind(), Some("photo"));
        assert!(!format!("{text:?}").contains("file.enc"));
        service.inbox.incoming.try_send(text).unwrap();
        let item = endpoint.read().unwrap().unwrap();
        assert!(service.downloads.is_empty());
        let fetch = |chat: &str, who: &str, kind: &str| {
            endpoint.download(false, chat, who, &item.message_id, kind)
        };
        assert!(fetch("998@g.us", &item.raw_jid, "photo").is_err());
        assert!(fetch(&item.chat_jid, "123@lid", "photo").is_err());
        assert!(fetch(&item.chat_jid, &item.raw_jid, "voice").is_err());
        assert!(
            endpoint
                .download(
                    true,
                    &item.chat_jid,
                    &item.raw_jid,
                    &item.message_id,
                    "photo"
                )
                .is_err()
        );
        let pending = fetch(&item.chat_jid, &item.raw_jid, "photo").unwrap();
        assert!(pending.poll().unwrap().is_none());
        pending.cancel();
        let request = service.downloads.try_recv().unwrap();
        assert!(request.reply.is_closed());

        let mut msg = Message::default();
        let voice = msg.audio_message.get_or_insert_default();
        voice.mimetype = Some("audio/ogg; codecs=opus".into());
        voice.ptt = Some(true);
        voice.file_length = Some(120);
        voice.direct_path = Some("/v/file.enc".into());
        voice.media_key = Some(vec![7; 32]);
        voice.file_sha256 = Some(vec![2; 32]);
        voice.file_enc_sha256 = Some(vec![5; 32]);
        voice.context_info =
            Some(build_quote_context("ack", own, &Message::text("earlier"))).into();
        let (_, private) = open(TextOptions {
            private_media: true,
            self_chat: true,
            ..TextOptions::default()
        });
        private.register(fixture.client());
        let direct_note = incoming(&received(direct(), msg.clone()), &private.inbox).unwrap();
        assert_eq!(direct_note.media_kind(), Some("voice"));
        assert!(direct_note.body.is_empty() && !direct_note.group_context.is_reply_to_assistant);
        let mut own = direct();
        own.source.is_from_me = true;
        own.source.sender = Jid::pn("15550002222");
        own.source.chat = own.source.sender.clone();
        assert!(incoming(&received(own, msg.clone()), &private.inbox).is_none());
        let note = incoming(&received(info, msg.clone()), &service.inbox).unwrap();
        assert_eq!(note.media_kind(), Some("voice"));
        assert!(note.body.is_empty() && note.group_context.is_reply_to_assistant);
        msg.audio_message.get_or_insert_default().seconds = Some(SECONDS + 1);
        assert!(Media::parse(&msg).is_none());
        msg.audio_message.get_or_insert_default().seconds = Some(1);
        msg.audio_message.get_or_insert_default().ptt = Some(false);
        assert!(Media::parse(&msg).is_none());
        fixture.shutdown().await.unwrap();
    }

    #[test]
    fn decode_actual_ogg_opus_silence_and_reject_garbage() {
        // Three 20 ms silence packets in a synthetic Ogg Opus stream.
        let note = vec![
            79, 103, 103, 83, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 132, 108, 217,
            36, 1, 19, 79, 112, 117, 115, 72, 101, 97, 100, 1, 1, 0, 0, 128, 187, 0, 0, 0, 0, 0,
            79, 103, 103, 83, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 26, 211, 183,
            97, 1, 19, 79, 112, 117, 115, 84, 97, 103, 115, 3, 0, 0, 0, 97, 112, 112, 0, 0, 0, 0,
            79, 103, 103, 83, 0, 4, 64, 11, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 34, 224, 90,
            127, 3, 3, 3, 3, 248, 255, 254, 248, 255, 254, 248, 255, 254,
        ];
        let pcm = decode_note(note).unwrap();
        assert_eq!(pcm.len(), 3 * 320 * 2);
        assert!(decode_note(b"OggSbogus".to_vec()).is_none());
    }
}
