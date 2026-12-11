//! Per-model options and metadata: Cohere and Qwen3-ASR controls and the GGUF dtype reader.

/// Cohere Transcribe 2 language hints and transcript style.
pub mod cohere;
/// Minimal GGUF metadata reader for dtype reporting.
pub mod gguf;
/// Qwen3-ASR language hints and generation controls.
pub mod qwen;
