//! Curated ElevenLabs voices from the RoomKit Python catalog.
use roomkit::voice::VoiceInfo;

const VOICES: &[(&str, &str, &str, &str)] = &[
    ("CwhRBWXzGAHq8TQ4Fs17", "Roger", "male", "laid-back, casual"),
    ("EXAVITQu4vr4xnSDxMaL", "Sarah", "female", "confident, warm"),
    ("FGY2WhTYpPnrIDTdsKH5", "Laura", "female", "upbeat, quirky"),
    (
        "IKne3meq5aSn9XLyUdCD",
        "Charlie",
        "male",
        "confident, energetic",
    ),
    ("JBFqnCBsd6RMkjVDRZzb", "George", "male", "warm narration"),
    ("N2lVS1w4EtoT3dr4eOWO", "Callum", "male", "gravelly, edgy"),
    (
        "SAz9YHcvj6GT2YYXdXww",
        "River",
        "neutral",
        "relaxed, neutral",
    ),
    ("SOYHLrjzK2X1ezoPC6cr", "Harry", "male", "animated"),
    ("TX3LPaxmHKxFdv7VOQHJ", "Liam", "male", "young, energetic"),
    ("Xb7hH8MSUJpSbSDYk0k2", "Alice", "female", "clear, friendly"),
    (
        "XrExE9yKIg1WjnnlVkGX",
        "Matilda",
        "female",
        "professional alto",
    ),
    ("bIHbv24MWmeRgasZH58o", "Will", "male", "conversational"),
    (
        "cgSgspJ2msm6clMCkdW9",
        "Jessica",
        "female",
        "young, playful",
    ),
    ("cjVigY5qzO86Huf0OWal", "Eric", "male", "smooth tenor"),
    ("hpp4J3VqNfWAUOO0d1Us", "Bella", "female", "warm, bright"),
    (
        "iP95p4xoKVk53GoZ742B",
        "Chris",
        "male",
        "natural, down-to-earth",
    ),
    (
        "nPczCjzI2devNBz1zQrb",
        "Brian",
        "male",
        "resonant, comforting",
    ),
    ("onwK4e9ZLuTAKqWW03F9", "Daniel", "male", "broadcast/news"),
    (
        "pFZP5JQG7iQjIQuC4Bku",
        "Lily",
        "female",
        "velvety narration",
    ),
    ("pNInz6obpgDQGcFmaJgB", "Adam", "male", "bright, deep tenor"),
    (
        "pqHfZKP75CvOlQylNhV4",
        "Bill",
        "male",
        "friendly, comforting",
    ),
];

pub(super) fn voices() -> Vec<VoiceInfo> {
    VOICES
        .iter()
        .map(|&(id, name, gender, description)| {
            let mut voice = VoiceInfo::new(id);
            voice.name = Some(name.into());
            voice.gender = Some(gender.into());
            voice.description = Some(description.into());
            voice
        })
        .collect()
}
