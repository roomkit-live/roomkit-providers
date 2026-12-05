//! Settings for a 16 kHz streaming transducer. Model files belong to the deployment.
use super::model::ModelFile;
use roomkit::ChannelError;
use serde::Deserialize;

/// A trusted export definition with paths and SHA-256 digests for all four files.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SherpaOnnxSttConfig {
    name: String,
    pub(super) encoder: ModelFile,
    pub(super) decoder: ModelFile,
    pub(super) joiner: ModelFile,
    pub(super) tokens: ModelFile,
    pub(super) language: Language,
    #[serde(default)]
    supported_languages: Option<Vec<String>>,
    pub(super) tail_padding_ms: u16,
}

impl SherpaOnnxSttConfig {
    /// Parse the JSON definition of an online transducer for CPU inference.
    ///
    /// # Errors
    /// Returns an error for malformed settings or an invalid language.
    pub fn from_json(json: &str) -> Result<Self, ChannelError> {
        let config: Self = serde_json::from_str(json)?;
        config.resolve(None)?;
        Ok(config)
    }

    /// The built-in French Kroko settings, including its 1.5 s acoustic tail.
    ///
    /// # Errors
    /// Returns an error for an invalid embedded definition.
    pub fn kroko_fr() -> Result<Self, ChannelError> {
        Self::from_json(include_str!("../../models/kroko-fr.json"))
    }

    /// The model label used in diagnostics.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Select the language for new sessions. Monolingual exports accept their language only.
    ///
    /// # Errors
    /// Returns an error if the language is invalid or incompatible with the model.
    pub fn set_language(&mut self, language: &str) -> Result<(), ChannelError> {
        let selected = self.resolve(Some(language))?.to_owned();
        if let Language::Stream(default) = &mut self.language {
            *default = selected;
        }
        Ok(())
    }

    pub(super) fn resolve<'a>(
        &'a self,
        requested: Option<&'a str>,
    ) -> Result<&'a str, ChannelError> {
        let value = self.language.resolve(requested)?;
        // Some native models silently fall back to auto for unrecognized prompt IDs.
        if let Some(languages) = &self.supported_languages {
            let tag = value.replace('_', "-");
            return languages
                .iter()
                .find(|code| code.eq_ignore_ascii_case(&tag))
                .map(String::as_str)
                .ok_or_else(|| {
                    format!("{} does not support the language prompt {value}", self.name).into()
                });
        }
        Ok(value)
    }

    // The native result does not expose a detected language. A multilingual prompt is a hint.
    pub(super) fn result_language(&self) -> Option<String> {
        match &self.language {
            Language::Fixed(language) => Some(language.clone()),
            Language::Stream(_) => None,
        }
    }

    /// The default language or the automatic detection setting used when opening a stream.
    pub fn language(&self) -> &str {
        match &self.language {
            Language::Fixed(lang) | Language::Stream(lang) => lang,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Language {
    Fixed(String),
    Stream(String),
}

impl Language {
    pub(super) fn per_stream(&self) -> bool {
        matches!(self, Self::Stream(_))
    }

    pub(super) fn resolve<'a>(
        &'a self,
        requested: Option<&'a str>,
    ) -> Result<&'a str, ChannelError> {
        let default = match self {
            Self::Fixed(default) | Self::Stream(default) => default,
        };
        let value = requested.unwrap_or(default).trim();
        if self.per_stream() && value.eq_ignore_ascii_case("auto") {
            return Ok("auto");
        }
        let mut parts = value.split(['-', '_']);
        let base = parts.next().unwrap_or_default();
        if !(2..=3).contains(&base.len())
            || !base.bytes().all(|b| b.is_ascii_alphabetic())
            || !parts.all(|p| {
                !p.is_empty() && p.len() <= 8 && p.bytes().all(|b| b.is_ascii_alphanumeric())
            })
        {
            return Err("invalid STT language code".into());
        }
        if let Self::Fixed(fixed) = self {
            if fixed.eq_ignore_ascii_case("auto")
                || !(value.eq_ignore_ascii_case(fixed) || base.eq_ignore_ascii_case(fixed))
            {
                return Err(format!("this STT model recognizes {fixed} only").into());
            }
            return Ok(fixed);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_language_accepts_regional_tags_without_enabling_native_prompts() {
        let mut config = SherpaOnnxSttConfig::kroko_fr().unwrap();
        config.set_language("fr-CA").unwrap();
        assert_eq!(config.language(), "fr");
        assert!(!config.language.per_stream());
        assert!(config.set_language("en").is_err());
    }

    #[test]
    fn each_stream_can_override_an_automatic_default() {
        let lang = Language::Stream("auto".into());
        assert_eq!(lang.resolve(Some("fr")).unwrap(), "fr");
        assert_eq!(lang.resolve(None).unwrap(), "auto");
        assert!(lang.resolve(Some("fr\0unused")).is_err());
        assert!(lang.resolve(Some("")).is_err());
    }
}
