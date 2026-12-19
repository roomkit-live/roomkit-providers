use roomkit::voice::VoiceInfo;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Catalog {
    pub speakers: Vec<SpeakerEntry>,
}

#[derive(Deserialize)]
pub(super) struct SpeakerEntry {
    id: String,
    label: Option<String>,
    scope: Option<String>,
    original_name: Option<String>,
    #[serde(default)]
    speaker_modes: Vec<String>,
}

impl From<SpeakerEntry> for VoiceInfo {
    fn from(speaker: SpeakerEntry) -> Self {
        let mut voice = Self::new(speaker.id);
        voice.name = speaker.label;
        if let Some(scope) = speaker.scope {
            if scope == "default"
                && let Some(file) = speaker.original_name
            {
                preset_metadata(&mut voice, &file);
            }
            voice.attributes.insert("scope".into(), scope);
        }
        if !speaker.speaker_modes.is_empty() {
            voice
                .attributes
                .insert("speaker_modes".into(), speaker.speaker_modes.join(","));
        }
        voice
    }
}

// Shipped files encode Name_language[-style]_gender_take. Never interpret
// user-uploaded filenames or labels as language or gender metadata.
fn preset_metadata(voice: &mut VoiceInfo, file: &str) {
    let Some((stem, _)) = file.rsplit_once('.') else {
        return;
    };
    let (language, gender) = match stem {
        "AmericanFemale" => ("en-US", "female"),
        "AmericanMale" => ("en-US", "male"),
        "BritishFemale" => ("en-GB", "female"),
        _ => {
            let mut parts = stem.split('_');
            let (Some(_), Some(tag), Some(sex), Some(take), None) = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            ) else {
                return;
            };
            let language = tag.split_once('-').map_or(tag, |(code, _)| code);
            if language.len() != 2
                || !language.bytes().all(|b| b.is_ascii_lowercase())
                || take.parse::<u32>().is_err()
            {
                return;
            }
            let gender = match sex {
                "M" => "male",
                "F" => "female",
                _ => return,
            };
            (language, gender)
        }
    };
    voice.language = Some(language.into());
    voice.gender = Some(gender.into());
}
