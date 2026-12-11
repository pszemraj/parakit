//! Process-wide runtime defaults, device selection, and thread counts.

use clap::ValueEnum;

/// Initialize Parakit's CrispASR defaults without replacing overrides.
///
/// Disables extra pointwise-Q8 and fused-QKV weight copies and enables windowed
/// Qwen audio attention and free-form Qwen context. Library callers
/// can use this initializer at startup or provide these environment variables
/// when launching their process; `Engine::open` does not change these four
/// controls. On Windows it does fill unset OpenMP and OpenBLAS thread controls,
/// see [`Engine::open_with_options`]. On Windows the defaults here are also
/// written to the C runtime's environment table.
///
/// [`Engine::open_with_options`]: super::Engine::open_with_options
///
/// # Safety
///
/// Call before starting any threads and before native model initialization.
/// Native code can read the process environment and caches these controls.
pub unsafe fn initialize_crispasr_runtime_defaults() {
    for (key, value) in [
        ("CRISPASR_FC_PW_Q8", "0"),
        ("CRISPASR_FC_FUSED_QKV", "0"),
        ("CRISP_AUDIO_WINDOWED_ATTN", "1"),
        ("CRISPASR_QWEN3_HOTWORDS_AS_CONTEXT", "1"),
    ] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, value);
            #[cfg(target_os = "windows")]
            set_windows_crt_env_default(key, value);
        }
    }
}

/// Mirror a startup default into the Windows C runtime's `getenv` table.
///
/// The C runtime copies the environment before Rust's `main`, and
/// `std::env::set_var` updates only the process environment block. CrispASR
/// reads these controls with `getenv`, which uses the C runtime copy; the
/// MSVC build shares that runtime with CrispASR through `/MD`.
#[cfg(target_os = "windows")]
fn set_windows_crt_env_default(key: &str, value: &str) {
    if let (Ok(key), Ok(value)) = (std::ffi::CString::new(key), std::ffi::CString::new(value)) {
        // SAFETY: Both arguments are NUL-terminated and `_putenv_s` copies
        // them. Callers uphold the single-threaded startup contract above.
        unsafe { libc::putenv_s(key.as_ptr(), value.as_ptr()) };
    }
}

/// Runtime CPU/GPU selection requested by the user.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, ValueEnum, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceMode {
    /// Keep CrispASR's default: use the best GPU when one is available,
    /// otherwise fall back to CPU.
    #[default]
    Auto,
    /// Force CrispASR to open the session without a GPU backend.
    Cpu,
    /// Require the GPU path. Device availability is validated by callers
    /// that can use the bundled ggml probe.
    Gpu,
}

impl DeviceMode {
    /// Stable CLI/log label.
    ///
    /// # Returns
    ///
    /// `auto`, `cpu`, or `gpu`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
        }
    }
}

/// Return the default CPU thread count for inference.
///
/// # Returns
///
/// A conservative count based on OS parallelism, falling back to two.
pub fn default_thread_count() -> usize {
    let available = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4);
    recommended_thread_count(available)
}

/// Convert available logical parallelism into an interactive-daemon default.
///
/// # Arguments
///
/// * `available_threads` - Logical CPUs the process may use; 0 is treated as 1.
///
/// # Returns
///
/// Roughly half the available logical CPUs, with guards for small machines.
/// Explicit `--threads` values bypass this default.
///
/// # Panics
///
/// Does not panic. The only division is by the constant 2.
pub fn recommended_thread_count(available_threads: usize) -> usize {
    let available_threads = available_threads.max(1);
    if available_threads == 1 {
        return 1;
    }
    (available_threads / 2).max(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_mode_labels_are_stable() {
        // Exhaustive over ValueEnum::value_variants() with no wildcard arm:
        // adding a DeviceMode variant without a matching label here is a
        // compile error, not a silently-missed test case. Mirrors the
        // value_variants() sweep pattern in config.rs's
        // assert_serde_matches_clap.
        for device in DeviceMode::value_variants() {
            let expected = match device {
                DeviceMode::Auto => "auto",
                DeviceMode::Cpu => "cpu",
                DeviceMode::Gpu => "gpu",
            };
            assert_eq!(device.as_str(), expected, "{device:?}");
        }
    }

    #[test]
    fn recommended_threads_are_valid_and_scale() {
        for (available, expected) in [
            (0, 1),
            (1, 1),
            (2, 2),
            (3, 2),
            (4, 2),
            (8, 4),
            (12, 6),
            (16, 8),
            (32, 16),
            (64, 32),
        ] {
            assert_eq!(recommended_thread_count(available), expected);
        }
    }
}
