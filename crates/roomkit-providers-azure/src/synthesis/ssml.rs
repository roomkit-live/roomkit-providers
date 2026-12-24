//! Only the provider writes markup. User text and configuration are literal values.
use super::{AzureSpeechTTSConfig, Result};
use std::fmt::Write;

pub(super) fn format(rate: u32) -> Result<&'static str> {
    Ok(match rate {
        8000 => "raw-8khz-16bit-mono-pcm",
        16000 => "raw-16khz-16bit-mono-pcm",
        22050 => "raw-22050hz-16bit-mono-pcm",
        24000 => "raw-24khz-16bit-mono-pcm",
        44100 => "raw-44100hz-16bit-mono-pcm",
        48000 => "raw-48khz-16bit-mono-pcm",
        _ => return Err("unsupported Azure Speech sample_rate".into()),
    })
}

pub(super) fn rate(value: &str) -> bool {
    if matches!(
        value,
        "x-slow" | "slow" | "medium" | "fast" | "x-fast" | "default"
    ) {
        return true;
    }
    let (number, max) = value
        .strip_suffix('%')
        .map_or((value, 1), |n| (n.strip_prefix(['+', '-']).unwrap_or(n), 3));
    let mut parts = number.split('.');
    let whole = parts.next().unwrap_or_default();
    (1..=max).contains(&whole.len())
        && whole.bytes().all(|b| b.is_ascii_digit())
        && parts.next().is_none_or(|fraction| {
            !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit())
        })
        && parts.next().is_none()
}

pub(super) fn language<'a>(voice: &'a str, language: Option<&'a str>) -> Result<&'a str> {
    if let Some(tag) = language {
        let mut parts = tag.split('-');
        let first = parts.next().unwrap_or_default();
        if (2..=3).contains(&first.len())
            && first.bytes().all(|b| b.is_ascii_alphabetic())
            && parts
                .all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Ok(tag);
        }
        return Err("language must be a BCP-47 tag".into());
    }
    if let Some((i, _)) = voice.match_indices('-').nth(1)
        && let Some(locale) = voice.get(..i)
        && let Some((lang, country)) = locale.split_once('-')
        && (2..=3).contains(&lang.len())
        && lang.bytes().all(|b| b.is_ascii_lowercase())
        && country.len() == 2
        && country.bytes().all(|b| b.is_ascii_uppercase())
    {
        return Ok(locale);
    }
    Err("voice names no locale, set language".into())
}

fn escaped(value: &str, attribute: bool) -> String {
    let mut result = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' if attribute => result.push_str("&quot;"),
            '\'' if attribute => result.push_str("&#x27;"),
            '\t' | '\n' | '\r' => result.push(c),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => result.push(c),
        }
    }
    result
}

pub(super) fn render(
    config: &AzureSpeechTTSConfig,
    voice: &str,
    text: &str,
) -> Result<Option<String>> {
    let language = language(voice, config.language.as_deref())?;
    let body = escaped(text, false);
    if body.trim().is_empty() {
        return Ok(None);
    }
    let mut xml = format!(
        r#"<speak version="1.0" xmlns="http://www.w3.org/2001/10/synthesis" xmlns:mstts="http://www.w3.org/2001/mstts" xml:lang="{language}"><voice name="{}">"#,
        escaped(voice, true)
    );
    if let Some(style) = &config.style {
        write!(
            xml,
            r#"<mstts:express-as style="{}">"#,
            escaped(style, true)
        )?;
    }
    if let Some(rate) = &config.rate {
        write!(xml, r#"<prosody rate="{rate}">{body}</prosody>"#)?;
    } else {
        xml.push_str(&body);
    }
    if config.style.is_some() {
        xml.push_str("</mstts:express-as>");
    }
    xml.push_str("</voice></speak>");
    Ok(Some(xml))
}
