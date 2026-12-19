use super::OpenAILiveProvider;
use roomkit::voice::VoiceInfo;
use roomkit_ai::ModelInfo;
type VoiceRow = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
);
const VOICES: &[VoiceRow] = &[
    ("marin", "Marin", "en", None, Some("Default GPT-Live voice")),
    ("cedar", "Cedar", "en", None, None),
    ("quartz", "Quartz", "en-AU", Some("female"), None),
    ("ripple", "Ripple", "en-AU", Some("male"), None),
    ("vesper", "Vesper", "en-GB", Some("male"), None),
    ("willow", "Willow", "en-IE", Some("female"), None),
    ("stone", "Stone", "en-IE", Some("male"), None),
    ("gleam", "Gleam", "en-US", Some("female"), None),
    ("meridian", "Meridian", "en-US", Some("male"), None),
    (
        "delta",
        "Delta",
        "en-US",
        Some("female"),
        Some("Southern US"),
    ),
    (
        "cinder",
        "Cinder",
        "en-US",
        Some("male"),
        Some("Southern US"),
    ),
    ("beacon", "Beacon", "en-PH", Some("male"), None),
    ("bossa", "Bossa", "pt-BR", Some("female"), None),
    ("tempo", "Tempo", "pt-BR", Some("male"), None),
    ("nuri", "Nuri", "de", Some("female"), None),
    ("juni", "Juni", "de", Some("female"), None),
    ("flitz", "Flitz", "de", Some("male"), None),
    ("brise", "Brise", "fr", Some("female"), None),
    ("sillage", "Sillage", "fr", Some("male"), None),
    ("nira", "Nira", "hi", Some("female"), None),
    ("harema", "Harema", "ja", Some("female"), None),
    ("shida", "Shida", "ja", Some("male"), None),
    ("noeul", "Noeul", "ko", Some("female"), None),
    ("tanyang", "Tanyang", "zh-CN", Some("male"), None),
    ("bailin", "Bailin", "zh-CN", Some("female"), None),
    ("senda", "Senda", "es-ES", Some("female"), None),
    ("lino", "Lino", "es-ES", Some("male"), None),
    ("yaz", "Yaz", "tr", Some("female"), None),
    ("orkun", "Orkun", "tr", Some("male"), None),
    ("sandeul", "Sandeul", "ko", Some("male"), None),
    ("aabha", "Aabha", "en-IN", Some("female"), None),
    ("yomna", "Yomna", "ar-EG", Some("female"), None),
    ("nader", "Nader", "ar-EG", Some("male"), None),
];
impl OpenAILiveProvider {
    /// Offline catalog of GPT-Live voices.
    pub fn available_voices() -> Vec<VoiceInfo> {
        VOICES
            .iter()
            .map(|&(id, name, lang, gender, description)| VoiceInfo {
                name: Some(name.into()),
                language: Some(lang.into()),
                gender: gender.map(str::to_owned),
                description: description.map(str::to_owned),
                ..VoiceInfo::new(id)
            })
            .collect()
    }
    /// Offline catalog of full-duplex speech models.
    pub fn available_models() -> Vec<ModelInfo> {
        [
            ("gpt-live-1.2", "GPT-Live 1.2"),
            ("gpt-live-1.1", "GPT-Live 1.1"),
            ("gpt-live-1", "GPT-Live 1"),
        ]
        .into_iter()
        .map(|(id, name)| ModelInfo {
            display_name: Some(name.into()),
            supports_vision: Some(false),
            capabilities: vec!["full_duplex".into(), "reasoning_delegation".into()],
            ..ModelInfo::new(id)
        })
        .collect()
    }
}
