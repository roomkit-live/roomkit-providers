//! Speech models and voices available without an API connection.
use roomkit::voice::VoiceInfo;
use roomkit_ai::ModelInfo;
pub(super) fn models() -> Vec<ModelInfo> {
    [
        (
            "gpt-realtime-2.1",
            "GPT Realtime 2.1",
            true,
            false,
            &["thinking"][..],
        ),
        (
            "gpt-realtime-2.1-mini",
            "GPT Realtime 2.1 Mini",
            true,
            false,
            &["thinking"][..],
        ),
        (
            "gpt-realtime-1.5",
            "GPT Realtime 1.5",
            false,
            false,
            &[][..],
        ),
        (
            "gpt-4o-realtime-preview",
            "GPT-4o Realtime (preview)",
            false,
            true,
            &[][..],
        ),
        (
            "gpt-4o-mini-realtime-preview",
            "GPT-4o Mini Realtime (preview)",
            false,
            true,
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
        ("marin", "Marin", "Recommended quality; realtime-exclusive"),
        ("cedar", "Cedar", "Recommended quality; realtime-exclusive"),
        ("alloy", "Alloy", ""),
        ("echo", "Echo", ""),
        ("shimmer", "Shimmer", ""),
        ("ash", "Ash", ""),
        ("ballad", "Ballad", ""),
        ("coral", "Coral", ""),
        ("sage", "Sage", ""),
        ("verse", "Verse", ""),
    ]
    .into_iter()
    .map(|(id, name, description)| VoiceInfo {
        name: Some(name.into()),
        description: (!description.is_empty()).then(|| description.to_owned()),
        ..VoiceInfo::new(id)
    })
    .collect()
}
