//! Source-language hints shared by the CLI, configuration and native sessions.

use super::BackendFamily;
use serde::Deserialize;
use std::str::FromStr;

type LanguageEntry = (&'static str, &'static str, bool);

/// A recognized source language, defaulting to automatic detection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Language(Option<&'static LanguageEntry>);

impl FromStr for Language {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("auto") {
            return Ok(Self::default());
        }
        LANGUAGES.iter().find(|(code, name, _)| {
            value.eq_ignore_ascii_case(code) || value.eq_ignore_ascii_case(name)
        }).map(|entry| Self(Some(entry))).ok_or_else(|| format!(
            "unknown language {value:?}. Use auto, a supported code such as en, or its English name."
        ))
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Language {
    /// # Returns
    /// The canonical code for configuration display, or `auto` for detection.
    pub fn code(self) -> &'static str {
        self.0.map_or("auto", |(code, ..)| code)
    }

    /// Translate the selection into the model's native language vocabulary.
    ///
    /// # Returns
    /// A supported hint, or `None` when the model should use its default behavior.
    pub fn hint_for(self, family: Option<BackendFamily>) -> Option<&'static str> {
        let &(code, name, cohere) = self.0?;
        match family {
            // Canonical names bypass the incomplete native code map (notably yue and fil).
            Some(BackendFamily::Qwen3) => Some(name),
            Some(BackendFamily::CohereV2) if cohere => Some(code),
            Some(BackendFamily::CohereV2 | BackendFamily::Parakeet) | None => None,
        }
    }

    /// # Returns
    /// Whether a specific language was requested but cannot be passed to this backend.
    pub fn ignored_by(self, family: Option<BackendFamily>) -> bool {
        self.0.is_some() && self.hint_for(family).is_none()
    }
}

// Code, Qwen prompt name and support in Cohere Transcribe 2.
const LANGUAGES: [LanguageEntry; 30] = [
    ("zh", "Chinese", true),
    ("en", "English", true),
    ("yue", "Cantonese", false),
    ("ar", "Arabic", true),
    ("de", "German", true),
    ("fr", "French", true),
    ("es", "Spanish", true),
    ("pt", "Portuguese", true),
    ("id", "Indonesian", false),
    ("it", "Italian", true),
    ("ko", "Korean", true),
    ("ru", "Russian", false),
    ("th", "Thai", false),
    ("vi", "Vietnamese", true),
    ("ja", "Japanese", true),
    ("tr", "Turkish", false),
    ("hi", "Hindi", false),
    ("ms", "Malay", false),
    ("nl", "Dutch", true),
    ("sv", "Swedish", false),
    ("da", "Danish", false),
    ("fi", "Finnish", false),
    ("pl", "Polish", true),
    ("cs", "Czech", false),
    ("fil", "Filipino", false),
    ("fa", "Persian", false),
    ("el", "Greek", true),
    ("hu", "Hungarian", false),
    ("mk", "Macedonian", false),
    ("ro", "Romanian", false),
];

#[cfg(test)]
mod tests {
    use super::*;
    use BackendFamily::{CohereV2, Parakeet, Qwen3};

    #[test]
    fn codes_and_names_select_the_same_native_hint() {
        let cohere = "ar de el en es fr it ja ko nl pl pt vi zh";
        for (code, name, _) in LANGUAGES {
            let lang = code.parse::<Language>().unwrap();
            assert_eq!(format!(" {} ", name.to_uppercase()).parse(), Ok(lang));
            assert_eq!(lang.code(), code);
            assert_eq!(lang.hint_for(Some(Qwen3)), Some(name));
            assert_eq!(
                lang.hint_for(Some(CohereV2)),
                cohere.split_whitespace().find(|&c| c == code)
            );
            assert!(lang.ignored_by(Some(Parakeet)));
            assert!(lang.ignored_by(None));
        }
    }

    #[test]
    fn automatic_detection_is_never_an_ignored_override() {
        let auto = " AUTO ".parse::<Language>().unwrap();
        assert_eq!(auto, Language::default());
        for family in [Some(Qwen3), Some(CohereV2), Some(Parakeet), None] {
            assert_eq!(auto.hint_for(family), None);
            assert!(!auto.ignored_by(family));
        }
        for invalid in ["", " ", "xx", "bn", "en-US", "English\0", "中文"] {
            assert!(invalid.parse::<Language>().is_err());
        }
    }
}
