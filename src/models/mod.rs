//! What a model is: backend families, named presets and selection, the on-disk cache, and per-model options.

/// Platform model cache directory and model-file validation.
pub mod cache;
/// Cohere Transcribe 2 language hints and transcript style.
pub mod cohere;
/// CrispASR backend families and their Parakit-specific capabilities.
pub mod family;
/// Minimal GGUF metadata reader for dtype reporting.
pub mod gguf;
/// Named model presets, their hosted and source metadata, and model selection.
pub mod preset;
/// Qwen3-ASR language hints and generation controls.
pub mod qwen;

pub use family::BackendFamily;
pub use preset::{
    resolve_model_selection, CheckpointSource, ModelPreset, ModelQuantization, ModelSelection,
    Q6Artifact,
};
