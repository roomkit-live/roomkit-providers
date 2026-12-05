//! French phonemes for a Kokoro export with a speaker table.
use super::SpeechModel;
use roomkit::ChannelError;
use sherpa_onnx::{GenerationConfig, OfflineTtsKokoroModelConfig, OfflineTtsModelConfig};
use std::path::{Path, PathBuf};

/// Local Kokoro model files and default speaker. French text is phonemized in process.
#[derive(Debug, Clone)]
pub struct KokoroFrench {
    /// Path to the ONNX model.
    pub model: PathBuf,
    /// Model token table.
    pub tokens: PathBuf,
    /// Packed speaker embeddings.
    pub voices: PathBuf,
    /// Speaker index from this model's speaker table.
    pub speaker: i32,
}
impl KokoroFrench {
    /// Open the layout of the multilingual Kokoro v1.0 INT8 release.
    pub fn from_directory(dir: &Path) -> Self {
        Self {
            model: dir.join("model.int8.onnx"),
            tokens: dir.join("tokens.txt"),
            voices: dir.join("voices.bin"),
            speaker: 30,
        }
    }
}
impl SpeechModel for KokoroFrench {
    fn name(&self) -> &'static str {
        "SherpaOnnxTTS"
    }
    fn default_voice(&self) -> String {
        if self.speaker == 30 {
            "ff_siwis".into()
        } else {
            self.speaker.to_string()
        }
    }
    fn validate_voice(&self, voice: &str) -> Result<(), ChannelError> {
        speaker_id(voice).map(|_| ())
    }
    fn native(&self) -> Result<OfflineTtsModelConfig, ChannelError> {
        Ok(OfflineTtsModelConfig {
            kokoro: OfflineTtsKokoroModelConfig {
                model: Some(super::file(&self.model)?),
                tokens: Some(super::file(&self.tokens)?),
                voices: Some(super::file(&self.voices)?),
                ..Default::default()
            },
            num_threads: 2,
            provider: Some("cpu".into()),
            ..Default::default()
        })
    }
    fn request(
        &self,
        text: String,
        voice: &str,
        speakers: i32,
    ) -> Result<(String, GenerationConfig), ChannelError> {
        let sid = speaker_id(voice)?;
        if !(0..speakers).contains(&sid) {
            return Err(format!("Kokoro speaker {sid} outside 0..{speakers}").into());
        }
        let ipa = french_ipa(&super::spoken_numbers(&text));
        let codepoints = ipa
            .chars()
            .map(|c| i32::try_from(u32::from(c)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((
            String::new(),
            GenerationConfig {
                sid,
                phoneme_codepoints: Some(vec![codepoints]),
                ..Default::default()
            },
        ))
    }
}

fn speaker_id(voice: &str) -> Result<i32, ChannelError> {
    if voice == "ff_siwis" {
        return Ok(30);
    }
    voice
        .parse::<i32>()
        .ok()
        .filter(|id| *id >= 0)
        .ok_or_else(|| format!("unknown Kokoro voice '{voice}'").into())
}
fn french_ipa(text: &str) -> String {
    // Piper Plus represents nasal vowels and /y/ with private codepoints. Kokoro expects IPA.
    let tokens = piper_plus_g2p::french::phonemize_french(text).concat();
    let mut ipa = String::new();
    for c in tokens.chars() {
        match piper_plus_g2p::token_map::pua_to_token(c) {
            Some("y_vowel") => ipa.push('y'),
            Some(token) => ipa.push_str(token),
            None => ipa.push(c),
        }
    }
    ipa
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_french_nasal_and_rounded_vowels_in_kokoros_alphabet() {
        let ipa = super::french_ipa("Un bon vin, une rue.");
        assert!(ipa.contains('\u{303}'));
        assert!(ipa.contains('y'));
        assert!(!ipa.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c)));
    }
}
