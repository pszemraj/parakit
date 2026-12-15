//! Command-line model controls shared by daemon startup and WAV transcription.

use super::{cohere::TranscriptMode, BackendFamily, Language, ModelPreset, ModelQuantization};
use crate::inference::{DeviceMode, InferenceOptions};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::Args;
use std::num::NonZeroUsize;
use std::path::PathBuf;

/// Explicit overrides, kept separate from saved preferences and model defaults.
#[derive(Args, Debug, Default, PartialEq)]
pub struct ModelArgs {
    /// Path to a local GGUF model file.
    #[arg(
        help_heading = "Model",
        short = 'm',
        long,
        value_name = "PATH",
        conflicts_with = "model_preset"
    )]
    pub model: Option<PathBuf>,

    /// Select a model preset (default: cohere-transcribe-2-nano). See --help for model-specific options.
    ///
    /// Qwen is experimental. Parakeet Redux is for testing only.
    #[arg(help_heading = "Model", long, value_enum)]
    pub model_preset: Option<ModelPreset>,

    /// Preset precision (default: q8_0). Cohere downloads Q6_K directly. Other presets prepare it locally.
    #[arg(help_heading = "Model", long, value_enum, conflicts_with = "model")]
    pub quantize: Option<ModelQuantization>,

    /// Source language code or English name (default: auto). Unsupported hints warn and are ignored.
    #[arg(help_heading = "Model", long)]
    pub language: Option<Language>,

    /// CPU inference threads. Defaults to half the logical CPUs, at least 2 (1 on a single-CPU machine).
    #[arg(help_heading = "Model", long, value_name = "N", value_parser = parse_thread_count)]
    pub threads: Option<NonZeroUsize>,

    /// Runtime compute device. The default, auto, prefers a GPU when available.
    #[arg(help_heading = "Model", long, value_enum)]
    pub device: Option<DeviceMode>,

    /// Qwen generation budget per native chunk (1 to 4096, default 512).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=4096),
        hide_short_help = true, help_heading = "Model-specific options")]
    pub qwen_max_new_tokens: Option<u32>,

    /// Cohere's native transcript style (default: clean), independent of Parakit's cleaning rules.
    #[arg(
        long,
        value_enum,
        hide_short_help = true,
        help_heading = "Model-specific options"
    )]
    pub cohere_transcript_mode: Option<TranscriptMode>,
}

impl ModelArgs {
    /// Point users of removed language flags at the replacement. Clap may
    /// otherwise suggest a different option with the same family prefix.
    ///
    /// # Returns
    /// A migration error for the retired flags, or the original parser error.
    pub fn explain_error(error: clap::Error) -> clap::Error {
        if let Some(ContextValue::String(flag)) = error.get(ContextKind::InvalidArg) {
            if error.kind() == ErrorKind::UnknownArgument
                && matches!(flag.as_str(), "--qwen-language" | "--cohere-language")
            {
                return clap::Error::raw(
                    error.kind(),
                    format!("{flag} was removed. Use --language instead.\n"),
                );
            }
        }
        error
    }

    /// # Returns
    /// Whether a local model needs a metadata probe for explicit inference controls.
    pub fn has_inference_overrides(&self) -> bool {
        self.language.is_some()
            || self.qwen_max_new_tokens.is_some()
            || self.cohere_transcript_mode.is_some()
    }

    /// # Returns
    /// The given defaults with explicit overrides, including a request for automatic detection.
    pub fn inference_options(&self, defaults: InferenceOptions) -> InferenceOptions {
        InferenceOptions {
            language: self.language.unwrap_or(defaults.language),
            qwen_max_new_tokens: self
                .qwen_max_new_tokens
                .map_or(defaults.qwen_max_new_tokens, |n| n as usize),
            cohere_transcript_mode: self
                .cohere_transcript_mode
                .unwrap_or(defaults.cohere_transcript_mode),
        }
    }

    /// Warn once at startup using the actual backend, including for local models.
    /// Saved family-specific preferences stay dormant until that family is selected.
    ///
    /// # Arguments
    /// * `options` - Effective preferences after command-line overrides.
    /// * `backend` - Native identifier reported by the opened model.
    /// * `warn` - Destination for each ignored option.
    pub fn warn_ignored(
        &self,
        options: &InferenceOptions,
        backend: &str,
        mut warn: impl FnMut(String),
    ) {
        let family = BackendFamily::from_crispasr_str(backend);
        if options.language.ignored_by(family) {
            let source = if self.language.is_some() {
                "--language"
            } else {
                "daemon.language"
            };
            warn(format!(
                "ignoring {source} {}. Parakit cannot apply this language hint to {backend}.",
                options.language.code()
            ));
        }
        if self.qwen_max_new_tokens.is_some() && family != Some(BackendFamily::Qwen3) {
            warn(format!(
                "ignoring --qwen-max-new-tokens for {backend} (Qwen only)"
            ));
        }
        if self.cohere_transcript_mode.is_some() && family != Some(BackendFamily::CohereV2) {
            warn(format!(
                "ignoring --cohere-transcript-mode for {backend} (Cohere only)"
            ));
        }
    }
}

/// Parse `--threads` with the same bounds config load applies to `daemon.threads`.
///
/// # Arguments
///
/// * `value` - Raw flag value.
///
/// # Returns
///
/// The thread count.
///
/// # Errors
///
/// Returns a message when `value` is not a positive integer or exceeds [`crate::inference::MAX_THREADS`].
fn parse_thread_count(value: &str) -> Result<NonZeroUsize, String> {
    let threads: NonZeroUsize = value.parse().map_err(|err| format!("{err}"))?;
    if threads.get() > crate::inference::MAX_THREADS {
        return Err(format!("must be at most {}", crate::inference::MAX_THREADS));
    }
    Ok(threads)
}
