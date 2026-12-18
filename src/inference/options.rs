//! Backend-specific inference controls and readiness option restoration.

use super::session::OwnedSession;
use crate::models::cohere::TranscriptMode;
use crate::models::{BackendFamily, Language};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const DEFAULT_MAX_NEW_TOKENS: usize = 512;

/// Requested inference controls. Only the active backend's controls reach CrispASR.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InferenceOptions {
    /// Shared source-language hint or automatic detection.
    pub language: Language,
    /// Generated-token budget per Qwen chunk, from 1 through 4096.
    pub qwen_max_new_tokens: usize,
    /// Cohere's transcript style before application-level cleaning.
    pub cohere_transcript_mode: TranscriptMode,
}

impl Default for InferenceOptions {
    fn default() -> Self {
        Self {
            language: Language::default(),
            qwen_max_new_tokens: DEFAULT_MAX_NEW_TOKENS,
            cohere_transcript_mode: TranscriptMode::default(),
        }
    }
}

/// Effective native controls shared by IPC status and transcription logs.
/// Keep the original flat wire keys so older clients can read these reports.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct InferenceControls {
    /// Canonical English name or automatic detection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qwen_language: Option<String>,
    /// Qwen generation budget per native chunk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qwen_max_new_tokens: Option<usize>,
    /// Canonical language code or automatic detection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cohere_language: Option<String>,
    /// Native Cohere transcript style.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cohere_transcript_mode: Option<String>,
}

impl InferenceOptions {
    /// Check the Qwen generation budget before acquisition or native conversion.
    ///
    /// # Returns
    /// Success for a budget between 1 and 4096 inclusive.
    ///
    /// # Errors
    /// Returns the accepted range for an invalid budget.
    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            (1..=4096).contains(&self.qwen_max_new_tokens),
            "Qwen max_new_tokens must be between 1 and 4096"
        );
        Ok(())
    }

    /// # Returns
    /// Only the controls applicable to the detected backend.
    pub(super) fn controls_for(self, family: Option<BackendFamily>) -> InferenceControls {
        let language = self.language.hint_for(family).unwrap_or("auto");
        match family {
            Some(BackendFamily::Qwen3) => InferenceControls {
                qwen_language: Some(language.into()),
                qwen_max_new_tokens: Some(self.qwen_max_new_tokens),
                ..Default::default()
            },
            Some(BackendFamily::CohereV2) => InferenceControls {
                cohere_language: Some(language.into()),
                cohere_transcript_mode: Some(self.cohere_transcript_mode.as_str().into()),
                ..Default::default()
            },
            Some(BackendFamily::Parakeet) | None => InferenceControls::default(),
        }
    }
}

/// Apply the detected family's native controls.
///
/// # Arguments
/// * `session` - Native session to configure.
/// * `family` - Detected backend, or `None` for an unrecognized model.
/// * `options` - Validated preferences for this launch.
///
/// # Returns
/// Success after applying supported settings.
///
/// # Errors
/// Reports a failed native setter.
pub(super) fn configure_inference(
    session: &impl InferenceOptionSession,
    family: Option<BackendFamily>,
    options: &InferenceOptions,
) -> Result<()> {
    let language = options.language.hint_for(family).unwrap_or("");
    match family {
        Some(BackendFamily::Qwen3) => {
            configure_qwen(session, language, options.qwen_max_new_tokens as i32)
                .map_err(anyhow::Error::msg)
                .context("could not configure Qwen inference")
        }
        Some(BackendFamily::CohereV2) => (|| {
            session.set_word_timestamps(false)?;
            session.set_source_language(language)?;
            session.set_transcript_mode(options.cohere_transcript_mode.as_str())
        })()
        .map_err(anyhow::Error::msg)
        .context("could not configure Cohere inference"),
        Some(BackendFamily::Parakeet) | None => Ok(()),
    }
}

/// Apply Qwen's language hint before its validated generation budget.
fn configure_qwen(
    session: &impl InferenceOptionSession,
    language: &str,
    max_new_tokens: i32,
) -> Result<(), String> {
    session.set_source_language(language)?;
    session.set_max_new_tokens(max_new_tokens)
}

/// Native controls used by session setup and readiness inference.
pub(super) trait InferenceOptionSession {
    /// Set the native source-language hint; an empty hint enables detection.
    ///
    /// # Returns
    /// Success after applying the hint.
    ///
    /// # Errors
    /// Reports a native option-setting failure.
    fn set_source_language(&self, language: &str) -> Result<(), String>;
    /// Set the native generation budget for the next transcription.
    ///
    /// # Returns
    /// Success after applying the budget.
    ///
    /// # Errors
    /// Reports a native option-setting failure.
    fn set_max_new_tokens(&self, budget: i32) -> Result<(), String>;
    /// # Returns
    /// Success after setting clean or verbatim transcript style.
    ///
    /// # Errors
    /// Reports a native setter failure.
    fn set_transcript_mode(&self, mode: &str) -> Result<(), String>;
    /// # Returns
    /// Success after setting word alignment behavior.
    ///
    /// # Errors
    /// Reports a native setter failure.
    fn set_word_timestamps(&self, enabled: bool) -> Result<(), String>;
}

impl InferenceOptionSession for OwnedSession {
    fn set_source_language(&self, language: &str) -> Result<(), String> {
        OwnedSession::set_source_language(self, language)
    }

    fn set_max_new_tokens(&self, budget: i32) -> Result<(), String> {
        OwnedSession::set_max_new_tokens(self, budget)
    }

    fn set_transcript_mode(&self, mode: &str) -> Result<(), String> {
        OwnedSession::set_transcript_mode(self, mode)
    }

    fn set_word_timestamps(&self, enabled: bool) -> Result<(), String> {
        OwnedSession::set_word_timestamps(self, enabled)
    }
}

/// Restore user controls after readiness setup, inference failure, or unwinding.
///
/// # Arguments
///
/// * `session` - Native session whose Qwen controls are temporarily replaced.
/// * `options` - The user's Qwen controls, restored once `infer` finishes.
/// * `infer` - Readiness inference run under automatic language and a 512-token budget.
///
/// # Returns
///
/// Success when `infer` succeeds and the user's controls are restored.
///
/// # Errors
///
/// Reports a failure to apply the readiness controls, the
/// error from `infer`, or a failure to restore the user's controls.
pub(super) fn with_readiness_options(
    session: &impl InferenceOptionSession,
    options: &InferenceOptions,
    infer: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let restore = QwenOptionRestore {
        session,
        language: options
            .language
            .hint_for(Some(BackendFamily::Qwen3))
            .unwrap_or(""),
        budget: options.qwen_max_new_tokens as i32,
        active: true,
    };
    // The probe deliberately uses the default budget, whatever the user's setting.
    let result = configure_qwen(session, "", DEFAULT_MAX_NEW_TOKENS as i32)
        .map_err(anyhow::Error::msg)
        .and_then(|()| infer());
    restore
        .restore()
        .context("restore Qwen options after readiness")?;
    result
}

struct QwenOptionRestore<'a, S: InferenceOptionSession> {
    session: &'a S,
    language: &'static str,
    budget: i32,
    active: bool,
}

impl<S: InferenceOptionSession> QwenOptionRestore<'_, S> {
    fn restore(mut self) -> Result<()> {
        self.active = false;
        configure_qwen(self.session, self.language, self.budget).map_err(anyhow::Error::msg)
    }
}

impl<S: InferenceOptionSession> Drop for QwenOptionRestore<'_, S> {
    fn drop(&mut self) {
        if self.active {
            let _ = configure_qwen(self.session, self.language, self.budget);
        }
    }
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
