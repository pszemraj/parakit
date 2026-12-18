//! Transcript style for Cohere Transcribe 2.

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

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn transcript_modes_accept_only_clean_and_verbatim() {
        assert_eq!(TranscriptMode::default(), TranscriptMode::Clean);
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
