//! Language hints and transcript style for Cohere Transcribe 2.

/// Native Cohere transcript style.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptMode {
    /// Produce a clean transcript for dictation.
    #[default]
    Clean,
    /// Retain spoken fillers and repetitions.
    Verbatim,
}

impl TranscriptMode {
    /// # Returns
    /// The spelling accepted by CrispASR, CLI, and config.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Verbatim => "verbatim",
        }
    }
}

/// Inference controls shared by Cohere Transcribe 2 and Nano.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CohereOptions {
    /// ISO language code; absent, empty, or `auto` enables language detection.
    pub language: Option<String>,
    /// Clean dictation by default, or verbatim transcription.
    pub transcript_mode: TranscriptMode,
}

impl CohereOptions {
    /// Validate the source-language hint.
    ///
    /// # Returns
    /// Success for automatic detection or one of the fourteen supported codes.
    ///
    /// # Errors
    /// Returns an error for an unsupported language code.
    pub fn validate(&self) -> Result<(), String> {
        self.normalized_language().map(|_| ())
    }

    /// Normalize the language hint for the native session.
    ///
    /// # Returns
    /// A lowercase ISO code, or `None` for automatic detection.
    ///
    /// # Errors
    /// Returns an error for an unsupported language code.
    pub fn normalized_language(&self) -> Result<Option<String>, String> {
        self.language
            .as_deref()
            .map_or(Ok(None), normalize_cohere_language)
    }

    /// # Returns
    /// The language sent to the native session, or `auto` for detection; shared by status and logs.
    pub fn language_label(&self) -> String {
        self.normalized_language()
            .ok()
            .flatten()
            .unwrap_or_else(|| "auto".to_owned())
    }
}

/// Normalize a Cohere Transcribe 2 language hint.
///
/// # Arguments
/// * `language` - Case-insensitive ISO code, empty text, or `auto`.
///
/// # Returns
/// A lowercase code, or `None` for automatic detection.
///
/// # Errors
/// Returns an error for codes outside Cohere's fourteen supported languages.
pub fn normalize_cohere_language(language: &str) -> Result<Option<String>, String> {
    let language = language.trim().to_ascii_lowercase();
    match language.as_str() {
        "" | "auto" => Ok(None),
        "ar" | "de" | "el" | "en" | "es" | "fr" | "it" | "ja" | "ko" | "nl" | "pl" | "pt" | "vi" | "zh" => Ok(Some(language)),
        _ => Err(format!("unsupported Cohere language {language:?}; use auto or one of ar, de, el, en, es, fr, it, ja, ko, nl, pl, pt, vi, zh")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn supported_language_codes_and_auto_are_normalized() {
        for code in [
            "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
        ] {
            assert_eq!(
                normalize_cohere_language(&format!(" {} ", code.to_ascii_uppercase()))
                    .unwrap()
                    .as_deref(),
                Some(code)
            );
        }
        for hint in ["", " ", "auto", " AUTO "] {
            assert_eq!(normalize_cohere_language(hint).unwrap(), None);
        }
        assert_eq!(
            CohereOptions::default().normalized_language().unwrap(),
            None
        );
        for hint in ["ru", "en-US", "English", "en\0"] {
            assert!(normalize_cohere_language(hint).is_err(), "{hint:?}");
        }
    }

    #[test]
    fn transcript_modes_accept_only_clean_and_verbatim() {
        assert_eq!(
            CohereOptions::default().transcript_mode,
            TranscriptMode::Clean
        );
        for mode in [TranscriptMode::Clean, TranscriptMode::Verbatim] {
            assert_eq!(
                TranscriptMode::from_str(mode.as_str(), false).unwrap(),
                mode
            );
            assert_eq!(
                serde_json::from_str::<TranscriptMode>(&format!("{:?}", mode.as_str())).unwrap(),
                mode
            );
        }
        assert!(TranscriptMode::from_str("raw", false).is_err());
        assert!(serde_json::from_str::<TranscriptMode>("\"raw\"").is_err());
    }
}
