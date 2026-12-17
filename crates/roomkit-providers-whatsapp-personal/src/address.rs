//! Validate phone numbers and protocol identifiers shared by chats, calls and groups.
use whatsapp_rust::prelude::Jid;

pub(super) fn destination(number: &str) -> Option<Jid> {
    let phone = number.strip_prefix('+')?;
    ((2..=15).contains(&phone.len()) && !phone.starts_with('0') && digits(phone))
        .then(|| Jid::pn(phone))
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn linked_id(id: &str) -> Option<Jid> {
    digits(id).then(|| Jid::lid(id))
}

pub(super) fn group_address(value: &str) -> Option<Jid> {
    let id = value.strip_suffix("@g.us")?;
    // Legacy groups have a creator and timestamp separated by a hyphen.
    let valid = digits(id)
        || id
            .split_once('-')
            .is_some_and(|(a, b)| digits(a) && digits(b));
    valid.then(|| Jid::group(id))
}

// Protocol participants and mentions must use a user JID, never a bare number.
pub(super) fn user_address(value: &str) -> Option<Jid> {
    if !value.ends_with("@lid") && !value.ends_with("@s.whatsapp.net") {
        return None;
    }
    recipient(value, false)
}

// Only user and group addresses. Never let a device, status, broadcast list
// or plaintext newsletter through the general SDK send entry point.
pub(super) fn recipient(value: &str, groups: bool) -> Option<Jid> {
    if let Some(id) = value.strip_suffix("@lid") {
        return linked_id(id);
    }
    if groups && value.ends_with("@g.us") {
        return group_address(value);
    }
    if value.starts_with('+') {
        return destination(value);
    }
    let phone = value.strip_suffix("@s.whatsapp.net").unwrap_or(value);
    destination(&format!("+{phone}"))
}

pub(super) fn sender_id(sender: &Jid, alt: Option<&Jid>) -> Option<String> {
    if sender.is_pn() {
        let number = format!("+{}", sender.user);
        destination(&number)?;
        return Some(number);
    }
    if !sender.is_lid() || !digits(&sender.user) {
        return None;
    }
    // A LID's digits are never a telephone number.
    if let Some(pn) = alt.filter(|jid| jid.is_pn()) {
        return sender_id(pn, None);
    }
    Some(sender.to_non_ad().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_international_phone_destinations() {
        for invalid in [
            "101",
            "+123@s.whatsapp.net",
            "+0100",
            "+1234567891234567",
            "+1",
            "+1 2",
        ] {
            assert!(destination(invalid).is_none());
        }
        assert_eq!(destination("+12025550123"), Some(Jid::pn("12025550123")));
    }

    #[test]
    fn direct_and_group_addresses_are_distinct() {
        for pn in ["+12025550123", "12025550123", "12025550123@s.whatsapp.net"] {
            assert_eq!(recipient(pn, false), Some(Jid::pn("12025550123")));
        }
        assert_eq!(
            recipient("12025550123@lid", false),
            Some(Jid::lid("12025550123"))
        );
        for group in ["1234", "123-456"] {
            let jid = format!("{group}@g.us");
            assert_eq!(recipient(&jid, true), Some(Jid::group(group)));
            assert!(recipient(&jid, false).is_none());
        }
        for invalid in [
            "",
            "0",
            "+01",
            "1:2@lid",
            "12:3@s.whatsapp.net",
            "12@newsletter",
            "status@broadcast",
            "12@g.us@lid",
            "12-@g.us",
            "1-2-3@g.us",
            "+123@lid",
            "123 @lid",
        ] {
            assert!(recipient(invalid, true).is_none(), "{invalid}");
        }
    }
}
