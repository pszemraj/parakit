//! Local extensions over the pinned CrispASR Rust bindings.
//!
//! The safe wrapper does not expose parameterized session open. This module
//! keeps the raw ABI use narrow so parakit can choose CPU or GPU at session
//! open without modifying the submodule.

use crate::models::BackendFamily;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_float, c_int};

// These session controls are exported by the pinned C API but have not yet
// reached its Rust declarations. Keep their ABI aligned with crispasr_session.h.
extern "C" {
    fn crispasr_session_set_transcript_mode(
        session: *mut crispasr_sys::CrispasrSession,
        mode: *const c_char,
    ) -> c_int;
    fn crispasr_session_set_word_timestamps(
        session: *mut crispasr_sys::CrispasrSession,
        enabled: c_int,
    ) -> c_int;
}

#[repr(C)]
struct CrispAsrOpenParamsV1 {
    abi_version: c_int,
    n_threads: c_int,
    use_gpu: c_int,
    verbosity: c_int,
    flash_attn: c_int,
    n_gpu_layers: c_int,
    reserved: [c_int; 6],
}

/// Largest CPU thread count parakit accepts. CrispASR's session-open entry points take a C `int`, so config load and `--threads` reject larger values before any model is fetched or opened.
pub const MAX_THREADS: usize = std::ffi::c_int::MAX as usize;

/// Convert a thread count to the C `int` that every CrispASR session-open entry point takes.
///
/// # Arguments
///
/// * `threads` - Requested CPU thread count.
///
/// # Returns
///
/// `threads` as a C `int`.
///
/// # Errors
///
/// Returns an error when `threads` exceeds `c_int::MAX`, so an out-of-range count is rejected instead of wrapping to a negative value.
pub(crate) fn crispasr_thread_count(threads: usize) -> Result<c_int, String> {
    c_int::try_from(threads)
        .map_err(|_| format!("thread count is too large for CrispASR: {threads}"))
}

/// Raw CrispASR session opened through `crispasr_session_open_with_params`.
pub(crate) struct OwnedSession {
    handle: *mut crispasr_sys::CrispasrSession,
}

// Not `Sync`: the engine owns and uses the session on one worker thread.
unsafe impl Send for OwnedSession {}

impl OwnedSession {
    /// Open a CrispASR session with explicit CPU/GPU parameters.
    ///
    /// # Arguments
    ///
    /// * `model_path` - GGUF model path passed to CrispASR.
    /// * `backend` - Backend label detected from the GGUF metadata.
    /// * `n_threads` - CPU thread count for CrispASR, from [`crispasr_thread_count`].
    /// * `use_gpu` - Whether CrispASR should enable GPU use during open.
    ///
    /// # Returns
    ///
    /// An owned raw session handle.
    ///
    /// # Errors
    ///
    /// Returns a string error if arguments cannot be represented for the C ABI
    /// or CrispASR returns a null session handle.
    pub(crate) fn open_with_params(
        model_path: &str,
        backend: &str,
        n_threads: c_int,
        use_gpu: bool,
    ) -> Result<Self, String> {
        let path = CString::new(model_path).map_err(|err| format!("invalid path: {err}"))?;
        let report_loader_backend = BackendFamily::from_crispasr_str(backend)
            .is_some_and(BackendFamily::reports_loader_backend);
        let backend =
            CString::new(backend).map_err(|err| format!("invalid backend name: {err}"))?;
        let params = CrispAsrOpenParamsV1 {
            abi_version: 2,
            n_threads,
            use_gpu: c_int::from(use_gpu),
            // Cohere level 1 reports the actual loader backend; chunk text
            // requires level 2. Daemon load policies suppress routine output.
            verbosity: c_int::from(report_loader_backend),
            flash_attn: 1,
            n_gpu_layers: -1,
            reserved: [0; 6],
        };
        let handle = unsafe {
            crispasr_sys::crispasr_session_open_with_params(
                path.as_ptr(),
                backend.as_ptr(),
                std::ptr::from_ref(&params).cast(),
            )
        };
        if handle.is_null() {
            let available = crispasr::Session::available_backends().join(",");
            return Err(format!(
                "Failed to open {model_path:?}. Library was built with: [{available}]"
            ));
        }

        Ok(Self { handle })
    }

    /// Return the backend label reported by CrispASR.
    ///
    /// # Returns
    ///
    /// A backend name such as `parakeet`, or an empty string if CrispASR
    /// returned a null backend pointer.
    pub(crate) fn backend(&self) -> String {
        let ptr = unsafe { crispasr_sys::crispasr_session_backend(self.handle) };
        c_string_lossy(ptr)
    }

    /// Set or clear the source-language hint, checking the native result.
    ///
    /// # Arguments
    ///
    /// * `language` - Canonical language name, or an empty string to clear the hint.
    ///
    /// # Returns
    ///
    /// Success after the native session accepts the hint.
    ///
    /// # Errors
    ///
    /// Returns an error for an interior NUL or a native setter failure.
    pub(crate) fn set_source_language(&self, language: &str) -> Result<(), String> {
        let language = CString::new(language).map_err(|err| err.to_string())?;
        let rc = unsafe {
            crispasr_sys::crispasr_session_set_source_language(self.handle, language.as_ptr())
        };
        if rc != 0 {
            return Err(format!("set_source_language failed (rc={rc})"));
        }
        Ok(())
    }

    /// Set Cohere's clean or verbatim transcript style.
    ///
    /// # Returns
    /// Success after the native session accepts the mode.
    ///
    /// # Errors
    /// Returns an error for an interior NUL or a native setter failure.
    pub(crate) fn set_transcript_mode(&self, mode: &str) -> Result<(), String> {
        let mode = CString::new(mode).map_err(|err| err.to_string())?;
        let rc = unsafe { crispasr_session_set_transcript_mode(self.handle, mode.as_ptr()) };
        if rc != 0 {
            return Err(format!("set_transcript_mode failed (rc={rc})"));
        }
        Ok(())
    }

    /// Enable or disable native word alignment.
    ///
    /// # Returns
    /// Success after the native session accepts the setting.
    ///
    /// # Errors
    /// Returns an error when the native setter fails.
    pub(crate) fn set_word_timestamps(&self, enabled: bool) -> Result<(), String> {
        let rc = unsafe { crispasr_session_set_word_timestamps(self.handle, c_int::from(enabled)) };
        if rc != 0 {
            return Err(format!("set_word_timestamps failed (rc={rc})"));
        }
        Ok(())
    }

    /// Set the validated generated-token budget, checking the native result.
    ///
    /// # Arguments
    ///
    /// * `max_new_tokens` - Budget already validated against Qwen's accepted range.
    ///
    /// # Returns
    ///
    /// Success after the native session accepts the budget.
    ///
    /// # Errors
    ///
    /// Returns an error when the native setter fails.
    pub(crate) fn set_max_new_tokens(&self, max_new_tokens: c_int) -> Result<(), String> {
        let rc = unsafe {
            crispasr_sys::crispasr_session_set_max_new_tokens(self.handle, max_new_tokens)
        };
        if rc != 0 {
            return Err(format!("set_max_new_tokens failed (rc={rc})"));
        }
        Ok(())
    }

    /// Set Qwen context text, or clear it with an empty string.
    ///
    /// # Arguments
    /// * `text` - UTF-8 text retained by the native session until replaced.
    ///
    /// # Returns
    /// Success after the native session accepts the text.
    ///
    /// # Errors
    /// Returns an error for an interior NUL or a native setter failure.
    pub(crate) fn set_hotwords(&self, text: &str) -> Result<(), String> {
        let text = CString::new(text).map_err(|err| err.to_string())?;
        let rc =
            unsafe { crispasr_sys::crispasr_session_set_hotwords(self.handle, text.as_ptr(), 1.0) };
        if rc != 0 {
            return Err(format!("set_hotwords failed (rc={rc})"));
        }
        Ok(())
    }

    /// Transcribe 16 kHz mono PCM through the raw session.
    ///
    /// # Returns
    ///
    /// Copied text from each CrispASR session segment.
    ///
    /// # Errors
    ///
    /// Returns a string error if the sample count exceeds the C ABI range or
    /// CrispASR returns a null result handle.
    ///
    /// # Panics
    ///
    /// Panics only if allocating the returned segment texts fails.
    pub(crate) fn transcribe(&self, pcm: &[f32]) -> Result<Vec<String>, String> {
        let n_samples = c_int::try_from(pcm.len())
            .map_err(|_| format!("audio buffer too large for CrispASR: {} samples", pcm.len()))?;
        let result = unsafe {
            crispasr_sys::crispasr_session_transcribe(
                self.handle,
                pcm.as_ptr().cast::<c_float>(),
                n_samples,
            )
        };
        if result.is_null() {
            return Err(format!(
                "crispasr_session_transcribe failed for backend {:?}",
                self.backend()
            ));
        }

        let result = OwnedResult(result);
        let mut segments = Vec::new();
        unsafe {
            let n_segments = crispasr_sys::crispasr_session_result_n_segments(result.0);
            for segment_index in 0..n_segments {
                segments.push(c_string_lossy(
                    crispasr_sys::crispasr_session_result_segment_text(result.0, segment_index),
                ));
            }
        }

        Ok(segments)
    }
}

impl Drop for OwnedSession {
    fn drop(&mut self) {
        unsafe {
            crispasr_sys::crispasr_session_close(self.handle);
        }
    }
}

struct OwnedResult(*mut crispasr_sys::CrispasrSessionResult);

impl Drop for OwnedResult {
    fn drop(&mut self) {
        unsafe {
            crispasr_sys::crispasr_session_result_free(self.0);
        }
    }
}

/// Convert a nullable C string pointer to an owned Rust string.
///
/// # Returns
///
/// An empty string for null pointers, otherwise a lossy UTF-8 conversion of
/// the NUL-terminated string.
pub(crate) fn c_string_lossy(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        // SAFETY: CrispASR and ggml return NUL-terminated strings for these
        // APIs, and null pointers are handled above.
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crispasr_thread_count_accepts_the_c_int_range_only() {
        let max = usize::try_from(i32::MAX).unwrap();
        assert_eq!(crispasr_thread_count(1), Ok(1));
        assert_eq!(crispasr_thread_count(max), Ok(i32::MAX));
        assert!(crispasr_thread_count(max + 1).is_err());
    }
}
