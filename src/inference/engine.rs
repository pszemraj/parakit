//! The engine that owns one CrispASR session and transcribes through it.

use super::context::{transcribe_scoped, ContextUsage};
use super::options::{configure_inference, with_readiness_options, InferenceOptions};
use super::runtime::DeviceMode;
use super::session::{c_string_lossy, crispasr_thread_count, OwnedSession};
use crate::models::cache::validate_model_file;
use crate::models::cohere::CohereOptions;
use crate::models::qwen::QwenOptions;
use crate::models::BackendFamily;
use anyhow::{bail, Context, Result};
use std::path::Path;

/// Thin wrapper so the rest of the code never touches `crispasr` directly.
///
/// Owned exclusively by the worker thread. The native session is `Send`
/// (we can move it across threads at startup) but not `Sync` (we can't
/// hand out `&Engine` from multiple threads). The architecture respects
/// that: only the worker thread ever calls `transcribe`.
pub struct Engine {
    session: OwnedSession,
    backend: String,
    backend_family: Option<BackendFamily>,
    threads: usize,
    device_mode: DeviceMode,
    qwen: Option<QwenOptions>,
    cohere: Option<CohereOptions>,
}

impl Engine {
    /// Open a GGUF model with a requested CPU thread count and device mode.
    ///
    /// Opens with default options through [`Self::open_with_options`], including
    /// its Windows thread-environment defaults.
    ///
    /// # Arguments
    ///
    /// * `model_path` - GGUF model file to load.
    /// * `threads` - CPU inference thread count requested from CrispASR.
    /// * `device_mode` - CPU/GPU behavior to request at session open.
    ///
    /// # Returns
    ///
    /// An initialized transcription engine.
    ///
    /// # Errors
    ///
    /// Returns an error if the thread count is zero or above `i32::MAX`, the model path is not a file or is not UTF-8, or CrispASR cannot load the model.
    pub fn open<P: AsRef<Path>>(
        model_path: P,
        threads: usize,
        device_mode: DeviceMode,
    ) -> Result<Self> {
        Self::open_with_options(
            model_path,
            threads,
            device_mode,
            &InferenceOptions::default(),
        )
    }

    /// Open a GGUF model, applying the detected backend's inference controls.
    ///
    /// On Windows, this first fills three process-environment variables that are
    /// still unset: `OMP_NUM_THREADS` to `threads`, `OPENBLAS_NUM_THREADS` to `1`,
    /// and `OMP_WAIT_POLICY` to `PASSIVE`. Existing values, including empty ones,
    /// are kept, and later opens in the same process keep the first values.
    /// These are set only in the operating system's environment block, after the
    /// native libraries have loaded, so whether a runtime that read its settings
    /// earlier observes them has not been measured. Set them in the launch
    /// environment to be certain.
    ///
    /// # Arguments
    ///
    /// * `model_path` - GGUF model file to load.
    /// * `threads` - CPU inference thread count requested from CrispASR.
    /// * `device_mode` - CPU/GPU behavior to request at session open.
    /// * `options` - Controls selected by the model's detected backend family.
    ///
    /// # Returns
    ///
    /// An initialized transcription engine with its session controls applied.
    ///
    /// # Errors
    ///
    /// Returns the model/thread errors of [`Self::open`], or an error when backend
    /// controls are invalid or rejected by the native session.
    pub fn open_with_options<P: AsRef<Path>>(
        model_path: P,
        threads: usize,
        device_mode: DeviceMode,
        options: &InferenceOptions,
    ) -> Result<Self> {
        if threads == 0 {
            return Err(anyhow::anyhow!("thread count must be at least 1"));
        }
        // Every device mode passes the same checked count, so an out-of-range value fails here instead of wrapping negative.
        let n_threads = crispasr_thread_count(threads).map_err(anyhow::Error::msg)?;
        let path = model_path.as_ref();
        validate_model_file(path)?;
        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("model path is not valid UTF-8"))?;

        #[cfg(target_os = "windows")]
        apply_windows_cpu_runtime_env_defaults(threads);

        let detected_backend = crispasr::Session::detect_backend(path_str)
            .map_err(|e| anyhow::anyhow!("crispasr backend detection failed: {e}"))
            .with_context(|| format!("failed to detect backend for model {}", path_str))?;
        let backend = validate_detected_backend(detected_backend)
            .with_context(|| format!("failed to detect backend for model {}", path_str))?;
        let backend_family = BackendFamily::from_crispasr_str(&backend);
        options
            .validate_for_backend(backend_family)
            .map_err(anyhow::Error::msg)?;
        let session = OwnedSession::open_with_params(
            path_str,
            &backend,
            n_threads,
            device_mode != DeviceMode::Cpu,
        )
        .map_err(|e| anyhow::anyhow!("crispasr open failed: {e}"))?;
        configure_inference(&session, backend_family, options)?;
        let backend = session.backend();
        let backend_family = BackendFamily::from_crispasr_str(&backend);
        let (qwen, cohere) = match backend_family {
            Some(BackendFamily::Qwen3) => (Some(options.qwen.clone()), None),
            Some(BackendFamily::CohereV2) => (None, Some(options.cohere.clone())),
            Some(BackendFamily::Parakeet) | None => (None, None),
        };
        Ok(Self {
            session,
            backend,
            backend_family,
            threads,
            device_mode,
            qwen,
            cohere,
        })
    }

    /// Transcribe Qwen readiness speech with temporary automatic/512 options.
    ///
    /// # Arguments
    /// * `pcm` - Embedded human speech at 16 kHz.
    ///
    /// # Returns
    /// Success after readiness and restoration of the user's options.
    ///
    /// # Errors
    /// Reports inference, configuration, or option-restoration errors.
    pub(crate) fn transcribe_readiness(&self, pcm: &[f32]) -> Result<()> {
        let options = self.qwen.as_ref().context("readiness requires Qwen")?;
        with_readiness_options(&self.session, options, || self.transcribe(pcm).map(|_| ()))
    }

    /// Return the CrispASR backend used for this model.
    ///
    /// # Returns
    ///
    /// A backend label such as `parakeet`, or `unknown` if not reported.
    pub fn backend(&self) -> &str {
        if self.backend.is_empty() {
            "unknown"
        } else {
            &self.backend
        }
    }

    /// Return the recognized model family for capability dispatch.
    ///
    /// # Returns
    /// The supported family, or `None` for another local CrispASR backend.
    pub fn backend_family(&self) -> Option<BackendFamily> {
        self.backend_family
    }

    /// # Returns
    /// Whether the loaded model accepts prior dictation as context.
    pub fn supports_prior_context(&self) -> bool {
        self.backend_family
            .is_some_and(BackendFamily::supports_prior_context)
    }

    /// Return the resolved Qwen controls, absent for other backends.
    ///
    /// # Returns
    /// The user options restored after every readiness probe.
    pub fn qwen_options(&self) -> Option<&QwenOptions> {
        self.qwen.as_ref()
    }

    /// Return the resolved Cohere controls, absent for other backends.
    ///
    /// # Returns
    /// The language hint and transcript mode sent to the native session.
    pub fn cohere_options(&self) -> Option<&CohereOptions> {
        self.cohere.as_ref()
    }

    /// Read the version reported by the linked native C API.
    ///
    /// # Returns
    /// A version string, or `None` when the native API provides none.
    pub fn native_api_version(&self) -> Option<String> {
        let version = unsafe { crispasr_sys::crispasr_c_api_version() };
        (!version.is_null()).then(|| c_string_lossy(version))
    }

    /// Return the requested inference thread count.
    ///
    /// # Returns
    ///
    /// The thread count passed to CrispASR when opening the session.
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Return the requested runtime device mode.
    ///
    /// # Returns
    ///
    /// The device mode passed when opening the engine.
    pub fn device_mode(&self) -> DeviceMode {
        self.device_mode
    }

    /// Transcribe 16 kHz mono PCM samples.
    ///
    /// # Returns
    ///
    /// The concatenated transcript text from all returned segments.
    ///
    /// # Errors
    ///
    /// Returns an error if CrispASR rejects the audio or inference fails.
    pub fn transcribe(&self, pcm: &[f32]) -> Result<String> {
        self.transcribe_with_context(pcm, None)
            .map(|(text, _)| text)
    }

    /// Transcribe one capture with optional prior text for Qwen3-ASR.
    ///
    /// Call [`initialize_crispasr_runtime_defaults`] at process startup, or set
    /// `CRISPASR_QWEN3_HOTWORDS_AS_CONTEXT=1`, to route the text as raw context.
    /// Without that native setting, context is ignored.
    /// This method does not reject silent PCM; the daemon filters it before inference.
    ///
    /// # Arguments
    /// * `pcm` - Mono PCM at 16 kHz, padded when shorter than one second.
    /// * `context` - Prior dictation text; ignored by other model backends.
    ///
    /// # Returns
    /// Joined transcript text and the context actually supplied. Captures shorter
    /// than one second and unusable context fall back to ordinary inference.
    /// Contextual inference that fails, returns no text, or copies the context is
    /// retried once without context, including on longer captures; the usage keeps
    /// the initial context length. A retry that returns no text is returned as is.
    /// No retry follows a failure to clear the context.
    ///
    /// # Errors
    /// Reports inference failures, an ordinary retry failure (naming the contextual
    /// error when one triggered the retry), or failure to clear the session's context.
    ///
    /// [`initialize_crispasr_runtime_defaults`]: super::initialize_crispasr_runtime_defaults
    pub fn transcribe_with_context(
        &self,
        pcm: &[f32],
        context: Option<&str>,
    ) -> Result<(String, ContextUsage)> {
        transcribe_scoped(
            &self.session,
            self.supports_prior_context(),
            raw_qwen_context_enabled(),
            pcm,
            context,
        )
    }
}

/// Check that explicitly requested model-specific controls apply to a GGUF model.
///
/// Detects the model's backend from its metadata without opening a session, and only when
/// `requested` is non-empty. It does not check that the file exists; callers validate that first.
///
/// # Arguments
/// * `path` - GGUF model file.
/// * `requested` - Families whose controls were explicitly supplied, in reporting order.
///
/// # Returns
/// Success when every requested family's controls apply to the detected backend.
///
/// # Errors
/// Fails if the path is not UTF-8, backend detection fails, or a requested family's controls
/// belong to a different backend (the message names the detected backend).
pub fn check_model_controls(path: &Path, requested: &[BackendFamily]) -> Result<()> {
    if requested.is_empty() {
        return Ok(());
    }
    let path = path.to_str().context("model path is not valid UTF-8")?;
    let backend = crispasr::Session::detect_backend(path).map_err(anyhow::Error::msg)?;
    BackendFamily::check_controls(
        requested,
        BackendFamily::from_crispasr_str(&backend),
        Some(&backend),
    )
}

/// Match the native runtime's environment table and integer flag semantics.
fn raw_qwen_context_enabled() -> bool {
    // Startup defaults precede native threads; inference only reads this value.
    // On Windows this also observes the CRT table used by CrispASR's getenv.
    unsafe {
        let value = libc::getenv(c"CRISPASR_QWEN3_HOTWORDS_AS_CONTEXT".as_ptr());
        !value.is_null() && libc::atoi(value) != 0
    }
}

fn validate_detected_backend(backend: String) -> Result<String> {
    let backend = backend.trim();
    if backend.is_empty() {
        bail!("crispasr backend detection returned an empty backend");
    }
    Ok(backend.to_string())
}

// `std::env::set_var` is sound from any thread on Windows. It updates only the
// operating system's environment block, not the C runtime's copy that `getenv`
// reads. Whether the OpenMP and OpenBLAS runtimes observe values set this late
// is unmeasured; see the Windows CPU benchmark item in docs/dev/README.md.
#[cfg(target_os = "windows")]
fn apply_windows_cpu_runtime_env_defaults(threads: usize) {
    for default in windows_cpu_runtime_env_defaults(threads, |key| std::env::var_os(key).is_some())
    {
        std::env::set_var(default.key, default.value);
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Eq, PartialEq)]
struct RuntimeEnvDefault {
    key: &'static str,
    value: String,
}

#[cfg(any(target_os = "windows", test))]
fn windows_cpu_runtime_env_defaults(
    threads: usize,
    mut is_set: impl FnMut(&str) -> bool,
) -> Vec<RuntimeEnvDefault> {
    [
        RuntimeEnvDefault {
            key: "OMP_NUM_THREADS",
            value: threads.to_string(),
        },
        RuntimeEnvDefault {
            key: "OPENBLAS_NUM_THREADS",
            value: "1".to_string(),
        },
        RuntimeEnvDefault {
            key: "OMP_WAIT_POLICY",
            value: "PASSIVE".to_string(),
        },
    ]
    .into_iter()
    .filter(|default| !is_set(default.key))
    .collect()
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
