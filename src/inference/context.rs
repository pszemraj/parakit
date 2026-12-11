//! Per-capture context scoping, retry fallback, and short-audio padding.

use super::session::OwnedSession;
use super::TARGET_RATE;
use anyhow::{Context, Result};
use std::borrow::Cow;

/// Minimum PCM length sent to CrispASR.
///
/// Very short captures can collapse to too few feature frames for the model
/// pipeline. Right-padding with silence keeps the hotkey behavior predictable
/// without dropping the user's utterance.
const MIN_INFERENCE_SAMPLES: usize = TARGET_RATE as usize;

/// Context actually supplied to inference for one completed capture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContextUsage {
    /// Unicode characters supplied to the first inference; zero for ordinary inference.
    pub chars: usize,
    /// Whether a contextual error, empty output, or copied output caused a second inference without context.
    pub retried: bool,
}

/// Native session operations behind the per-capture context fallback.
pub(super) trait ContextSession {
    /// Set the session's raw context; empty text clears it.
    ///
    /// # Returns
    /// Success once the session holds the text.
    ///
    /// # Errors
    /// Reports text the session rejects.
    fn set_context(&self, text: &str) -> Result<(), String>;

    /// Run inference over the session's current context.
    ///
    /// # Returns
    /// The joined transcript text.
    ///
    /// # Errors
    /// Reports a failed native inference.
    fn infer(&self, pcm: &[f32]) -> Result<String>;
}

impl ContextSession for OwnedSession {
    fn set_context(&self, text: &str) -> Result<(), String> {
        self.set_hotwords(text)
    }

    fn infer(&self, pcm: &[f32]) -> Result<String> {
        self.transcribe(pcm)
            .map(join_segment_text)
            .map_err(|e| anyhow::anyhow!("crispasr transcribe failed: {e}"))
    }
}

/// Scope optional context to one inference and retry once without it when it misbehaves.
///
/// Context is used only on a session whose backend supports it (Qwen) with raw context routing enabled and
/// at least [`MIN_INFERENCE_SAMPLES`] of audio. The native error cannot say why a
/// contextual call failed, so any contextual error, whitespace-only output, or
/// copied output is retried once without context. A failed clear leaves the
/// session state uncertain, so it is never followed by a retry.
///
/// # Arguments
///
/// * `session` - Native session that runs inference and holds the context.
/// * `supports_context` - Whether the session's backend takes prior context (`supports_prior_context`), which is Qwen only. This decides whether this session can use the requested context for this audio.
/// * `raw_context` - Whether the native runtime routes the context text as raw context.
/// * `pcm` - Mono 16 kHz samples; padded when shorter than one second.
/// * `context` - Prior dictation text, ignored when unusable.
///
/// # Returns
///
/// The joined transcript text and the context actually supplied.
///
/// # Errors
///
/// Reports an inference failure, an ordinary retry failure (naming the contextual
/// error when one triggered the retry), or failure to clear the session's context.
pub(super) fn transcribe_scoped<S: ContextSession>(
    session: &S,
    supports_context: bool,
    raw_context: bool,
    pcm: &[f32],
    context: Option<&str>,
) -> Result<(String, ContextUsage)> {
    let mut context = context.filter(|text| {
        !text.is_empty() && supports_context && raw_context && pcm.len() >= MIN_INFERENCE_SAMPLES
    });
    let restore = supports_context.then(|| QwenContextRestore {
        session,
        active: true,
    });
    if restore.is_some() && session.set_context(context.unwrap_or_default()).is_err() {
        context = None;
        session.set_context("").map_err(anyhow::Error::msg)?;
    }
    let pcm = pad_short_pcm(pcm);
    let result = session.infer(pcm.as_ref());
    let cleared = restore.map_or(Ok(()), QwenContextRestore::clear);
    let mut usage = ContextUsage {
        chars: context.map_or(0, |prior| prior.chars().count()),
        retried: false,
    };
    let text = match (result, cleared) {
        (Err(error), Err(clear_error)) => {
            eprintln!("parakit: warning: failed to clear Qwen context: {clear_error:#}");
            return Err(error);
        }
        (Ok(_), Err(error)) => return Err(error.context("clear Qwen context after transcription")),
        (Ok(text), Ok(())) => match context {
            Some(prior) if text.trim().is_empty() || copies_context(&text, prior) => session
                .infer(pcm.as_ref())
                .context("ordinary inference retry after unusable Qwen context")?,
            _ => return Ok((text, usage)),
        },
        (Err(error), Ok(())) if context.is_none() => return Err(error),
        (Err(error), Ok(())) => session.infer(pcm.as_ref()).map_err(|retry| {
            retry.context(format!(
                "ordinary inference retry after Qwen context failed ({error:#})"
            ))
        })?,
    };
    usage.retried = true;
    Ok((text, usage))
}

/// Detect a whole short output or a five-word run copied from prior text.
fn copies_context(output: &str, context: &str) -> bool {
    let words = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let output = words(output);
    let context = words(context);
    let run = output.len().min(5);
    run != 0
        && context.len() >= run
        && output
            .windows(run)
            .any(|candidate| context.windows(run).any(|prior| candidate == prior))
}

/// Clear per-call context on early returns and unwinding.
struct QwenContextRestore<'a, S: ContextSession> {
    session: &'a S,
    active: bool,
}

impl<S: ContextSession> QwenContextRestore<'_, S> {
    fn clear(mut self) -> Result<()> {
        self.session.set_context("").map_err(anyhow::Error::msg)?;
        self.active = false;
        Ok(())
    }
}

impl<S: ContextSession> Drop for QwenContextRestore<'_, S> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.session.set_context("");
        }
    }
}

fn join_segment_text(segments: impl IntoIterator<Item = String>) -> String {
    let mut out = String::new();
    for seg in segments {
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(seg.trim());
    }
    out
}

fn pad_short_pcm(pcm: &[f32]) -> Cow<'_, [f32]> {
    if pcm.len() >= MIN_INFERENCE_SAMPLES {
        return Cow::Borrowed(pcm);
    }

    let mut padded = Vec::with_capacity(MIN_INFERENCE_SAMPLES);
    padded.extend_from_slice(pcm);
    padded.resize(MIN_INFERENCE_SAMPLES, 0.0);
    Cow::Owned(padded)
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
