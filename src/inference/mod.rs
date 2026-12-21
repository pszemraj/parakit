//! Model inference through one owned CrispASR session.
//!
//! `engine` owns the session and transcribes through it, `context` scopes prior
//! dictation to one capture, `options` applies each family's native controls,
//! `runtime` holds process defaults, device modes, and thread counts, and
//! `session` wraps the raw CrispASR ABI. `gpu` and `warmup` are public siblings.

mod context;
mod engine;
/// Bundled ggml device diagnostics.
#[cfg(feature = "bundled")]
pub mod gpu;
mod options;
mod runtime;
mod session;
/// Synthetic warmup audio used by daemon and validation tools.
pub mod warmup;

pub use context::ContextUsage;
pub use engine::{detect_model_backend, Engine};
pub use options::{InferenceControls, InferenceOptions};
pub use runtime::{
    default_thread_count, initialize_crispasr_runtime_defaults, recommended_thread_count,
    DeviceMode,
};
pub use session::MAX_THREADS;

/// Sample rate every supported ASR model expects.
pub const TARGET_RATE: u32 = 16_000;
