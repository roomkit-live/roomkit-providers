//! Speech models and voices available without an API connection.
use roomkit::voice::VoiceInfo;
use roomkit_ai::ModelInfo;
pub(super) fn models() -> Vec<ModelInfo> {
    [
        ("gemini-4-live", "Gemini 4 Live", true, false, &[][..]),
        ("gemini-live-1", "Gemini Live 1", true, false, &[][..]),
        (
            "gemini-live-duplex-1",
            "Gemini Live Duplex 1",
            true,
            false,
            &["full_duplex"][..],
        ),
        ("gemini-3.8-live", "Gemini 3.8 Live", true, false, &[][..]),
        (
            "gemini-3.8-live-extended-thinking",
            "Gemini 3.8 Live Extended Thinking",
            true,
            false,
            &[][..],
        ),
        (
            "gemini-3.1-flash-live-preview",
            "Gemini 3.1 Flash Live (preview)",
            true,
            true,
            &[][..],
        ),
        (
            "gemini-2.5-flash-native-audio-preview-12-2025",
            "Gemini 2.5 Flash Native Audio (preview)",
            true,
            false,
            &[][..],
        ),
        (
            "gemini-2.0-flash-live-001",
            "Gemini 2.0 Flash Live",
            true,
            false,
            &[][..],
        ),
    ]
    .into_iter()
    .map(|(id, name, vision, deprecated, features)| ModelInfo {
        display_name: Some(name.into()),
        supports_vision: Some(vision),
        deprecated,
        capabilities: features.iter().map(|s: &&str| (*s).to_owned()).collect(),
        ..ModelInfo::new(id)
    })
    .collect()
}
pub(super) fn voices() -> Vec<VoiceInfo> {
    [
        ("Zephyr", "Zephyr", "Bright"),
        ("Puck", "Puck", "Upbeat"),
        ("Charon", "Charon", "Informative"),
        ("Kore", "Kore", "Firm"),
        ("Fenrir", "Fenrir", "Excitable"),
        ("Leda", "Leda", "Youthful"),
        ("Orus", "Orus", "Firm"),
        ("Aoede", "Aoede", "Breezy"),
        ("Callirrhoe", "Callirrhoe", "Easy-going"),
        ("Autonoe", "Autonoe", "Bright"),
        ("Enceladus", "Enceladus", "Breathy"),
        ("Iapetus", "Iapetus", "Clear"),
        ("Umbriel", "Umbriel", "Easy-going"),
        ("Algieba", "Algieba", "Smooth"),
        ("Despina", "Despina", "Smooth"),
        ("Erinome", "Erinome", "Clear"),
        ("Algenib", "Algenib", "Gravelly"),
        ("Rasalgethi", "Rasalgethi", "Informative"),
        ("Laomedeia", "Laomedeia", "Upbeat"),
        ("Achernar", "Achernar", "Soft"),
        ("Alnilam", "Alnilam", "Firm"),
        ("Schedar", "Schedar", "Even"),
        ("Gacrux", "Gacrux", "Mature"),
        ("Pulcherrima", "Pulcherrima", "Forward"),
        ("Achird", "Achird", "Friendly"),
        ("Zubenelgenubi", "Zubenelgenubi", "Casual"),
        ("Vindemiatrix", "Vindemiatrix", "Gentle"),
        ("Sadachbia", "Sadachbia", "Lively"),
        ("Sadaltager", "Sadaltager", "Knowledgeable"),
        ("Sulafat", "Sulafat", "Warm"),
    ]
    .into_iter()
    .map(|(id, name, description)| VoiceInfo {
        name: Some(name.into()),
        description: (!description.is_empty()).then(|| description.to_owned()),
        ..VoiceInfo::new(id)
    })
    .collect()
}
