//! CrispASR backend families and their Parakit-specific capabilities.

/// A CrispASR backend family with Parakit-specific inference controls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendFamily {
    /// NVIDIA Parakeet and its derivatives.
    Parakeet,
    /// Qwen3-ASR.
    Qwen3,
    /// Cohere Transcribe 2 and Transcribe 2 Nano.
    CohereV2,
}

impl BackendFamily {
    /// Return the canonical backend name used by CrispASR.
    ///
    /// # Returns
    /// The native backend identifier.
    pub const fn as_crispasr_str(self) -> &'static str {
        match self {
            Self::Parakeet => "parakeet",
            Self::Qwen3 => "qwen3",
            Self::CohereV2 => "cohere_v2",
        }
    }

    /// Map a native backend name to a known family.
    ///
    /// # Returns
    /// The matching family, or `None` for other backend names.
    pub fn from_crispasr_str(backend: &str) -> Option<Self> {
        match backend {
            "parakeet" => Some(Self::Parakeet),
            "qwen3" => Some(Self::Qwen3),
            "cohere_v2" => Some(Self::CohereV2),
            _ => None,
        }
    }

    /// # Returns
    /// Whether the backend accepts prior dictation as context.
    pub const fn supports_prior_context(self) -> bool {
        matches!(self, Self::Qwen3)
    }

    /// # Returns
    /// Whether warmup must decode a speech sample to verify readiness.
    pub const fn needs_readiness_probe(self) -> bool {
        matches!(self, Self::Qwen3)
    }

    /// Estimate the memory needed to reload a model on the selected GPU.
    ///
    /// # Arguments
    /// * `model_bytes` - Size of the selected GGUF file.
    /// * `gpu_name` - Preferred ggml device name, such as Metal's `MTL0`.
    ///
    /// # Returns
    /// Bytes needed for model registrations and typical dictation workspace.
    /// Longer audio can exceed this estimate. See docs/dev/memory.md.
    pub fn reload_gpu_required_bytes(self, model_bytes: u64, gpu_name: Option<&str>) -> u64 {
        let (model_views, workspace) = match self {
            Self::Qwen3 => {
                // On Metal the main model and audio tower each register a full-file mmap view.
                let views = if gpu_name.is_some_and(|name| name.starts_with("MTL")) {
                    2
                } else {
                    1
                };
                // Qwen Q8_0 CUDA/Vulkan runs needed more than one GiB beyond weights.
                (views, 2 << 30)
            }
            Self::Parakeet | Self::CohereV2 => (1, 1 << 30),
        };
        model_bytes
            .saturating_mul(model_views)
            .saturating_add(workspace)
    }

    /// # Returns
    /// The prefix used for the backend's native stderr messages.
    pub const fn native_stderr_prefix(self) -> &'static str {
        match self {
            Self::Parakeet => "parakeet: ",
            Self::Qwen3 => "qwen3_asr: ",
            Self::CohereV2 => "cohere_v2: ",
        }
    }
}

impl std::fmt::Display for BackendFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_crispasr_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_names_and_capabilities_follow_family() {
        for (family, name, context, readiness) in [
            (BackendFamily::Parakeet, "parakeet", false, false),
            (BackendFamily::Qwen3, "qwen3", true, true),
            (BackendFamily::CohereV2, "cohere_v2", false, false),
        ] {
            assert_eq!(family.as_crispasr_str(), name);
            assert_eq!(BackendFamily::from_crispasr_str(name), Some(family));
            assert_eq!(family.supports_prior_context(), context, "{family}");
            assert_eq!(family.needs_readiness_probe(), readiness, "{family}");
        }
        assert_eq!(BackendFamily::from_crispasr_str("whisper"), None);
    }
}
