//! Backend-specific inference controls and readiness option restoration.

use super::session::OwnedSession;
use crate::models::cohere::CohereOptions;
use crate::models::qwen::{QwenOptions, DEFAULT_MAX_NEW_TOKENS};
use crate::models::BackendFamily;
use anyhow::{Context, Result};

/// Inference controls grouped by the backend that consumes them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InferenceOptions {
    /// Qwen language and generation controls, ignored by other families.
    pub qwen: QwenOptions,
    /// Cohere language and transcript style, ignored by other families.
    pub cohere: CohereOptions,
}

impl InferenceOptions {
    /// Validate only the controls the detected backend family consumes.
    ///
    /// # Arguments
    ///
    /// * `family` - Detected backend family, or `None` for another local CrispASR backend.
    ///
    /// # Returns
    ///
    /// Success when the family's controls are valid or the family consumes none.
    ///
    /// # Errors
    ///
    /// Reports the Qwen or Cohere validation message for an invalid control of that family.
    pub(super) fn validate_for_backend(&self, family: Option<BackendFamily>) -> Result<(), String> {
        match family {
            Some(BackendFamily::Qwen3) => self.qwen.validate(),
            Some(BackendFamily::CohereV2) => self.cohere.validate(),
            Some(BackendFamily::Parakeet) | None => Ok(()),
        }
    }
}

/// Apply only the detected family's native controls.
///
/// # Arguments
///
/// * `session` - Native session that receives the controls.
/// * `family` - Detected backend family, or `None` for another local CrispASR backend.
/// * `options` - Controls; only the detected family's are read.
///
/// # Returns
///
/// Success once the family's controls are applied; other families need none.
///
/// # Errors
///
/// Reports an invalid language or a native setter failure for Qwen or Cohere.
pub(super) fn configure_inference(
    session: &impl InferenceOptionSession,
    family: Option<BackendFamily>,
    options: &InferenceOptions,
) -> Result<()> {
    match family {
        Some(BackendFamily::Qwen3) => {
            let language = options
                .qwen
                .normalized_language()
                .map_err(anyhow::Error::msg)?;
            configure_qwen(
                session,
                language.as_deref().unwrap_or(""),
                options.qwen.max_new_tokens as i32,
            )
            .map_err(anyhow::Error::msg)
            .context("could not configure Qwen inference")
        }
        Some(BackendFamily::CohereV2) => {
            let language = options
                .cohere
                .normalized_language()
                .map_err(anyhow::Error::msg)?;
            (|| {
                session.set_word_timestamps(false)?;
                session.set_source_language(language.as_deref().unwrap_or(""))?;
                session.set_transcript_mode(options.cohere.transcript_mode.as_str())
            })()
            .map_err(anyhow::Error::msg)
            .context("could not configure Cohere inference")
        }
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
/// Reports an invalid user language, a failure to apply the readiness controls, the
/// error from `infer`, or a failure to restore the user's controls.
pub(super) fn with_readiness_options(
    session: &impl InferenceOptionSession,
    options: &QwenOptions,
    infer: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let restore = QwenOptionRestore {
        session,
        language: options
            .normalized_language()
            .map_err(anyhow::Error::msg)?
            .unwrap_or_default(),
        budget: options.max_new_tokens as i32,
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
    language: String,
    budget: i32,
    active: bool,
}

impl<S: InferenceOptionSession> QwenOptionRestore<'_, S> {
    fn restore(mut self) -> Result<()> {
        self.active = false;
        configure_qwen(self.session, &self.language, self.budget).map_err(anyhow::Error::msg)
    }
}

impl<S: InferenceOptionSession> Drop for QwenOptionRestore<'_, S> {
    fn drop(&mut self) {
        if self.active {
            let _ = configure_qwen(self.session, &self.language, self.budget);
        }
    }
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
