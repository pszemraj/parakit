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
    /// Every backend family, for exhaustive iteration.
    pub const ALL: [Self; 3] = [Self::Parakeet, Self::Qwen3, Self::CohereV2];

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
        Self::ALL
            .into_iter()
            .find(|family| family.as_crispasr_str() == backend)
    }

    /// # Returns
    /// Whether the backend accepts prior dictation as context.
    pub const fn supports_prior_context(self) -> bool {
        match self {
            Self::Parakeet => false,
            Self::Qwen3 => true,
            Self::CohereV2 => false,
        }
    }

    /// # Returns
    /// Whether warmup must decode a speech sample to verify readiness.
    pub const fn needs_readiness_probe(self) -> bool {
        match self {
            Self::Parakeet => false,
            Self::Qwen3 => true,
            Self::CohereV2 => false,
        }
    }

    /// # Returns
    /// Whether opening the model at verbosity 1 makes the native loader report its backend.
    pub const fn reports_loader_backend(self) -> bool {
        match self {
            Self::Parakeet => false,
            Self::Qwen3 => false,
            Self::CohereV2 => true,
        }
    }

    /// # Returns
    /// The error text for model-specific flags applied to another model, or `None` if the
    /// family has no model-specific flags.
    const fn controls_requirement(self) -> Option<&'static str> {
        match self {
            Self::Parakeet => None,
            Self::Qwen3 => Some("Qwen controls require a Qwen3-ASR model"),
            Self::CohereV2 => Some("Cohere controls require a Cohere Transcribe 2 model"),
        }
    }

    /// Check that explicitly requested model-specific controls apply to the model.
    ///
    /// # Arguments
    /// * `requested` - Families whose controls were explicitly supplied, in reporting order.
    /// * `model` - The model's family, or `None` for an unrecognized backend.
    /// * `detected` - Raw backend label to append to the message for a detected GGUF.
    ///
    /// # Returns
    /// Success when every requested family's controls apply to `model`.
    ///
    /// # Errors
    /// Reports the first requested family, in the given order, that has controls and differs
    /// from `model`.
    pub fn check_controls(
        requested: &[Self],
        model: Option<Self>,
        detected: Option<&str>,
    ) -> anyhow::Result<()> {
        for &family in requested {
            let Some(requirement) = family.controls_requirement() else {
                continue;
            };
            if model != Some(family) {
                match detected {
                    Some(backend) => anyhow::bail!("{requirement} (detected {backend})"),
                    None => anyhow::bail!("{requirement}"),
                }
            }
        }
        Ok(())
    }

    /// Estimate the memory needed to reload a model on the selected GPU.
    ///
    /// # Arguments
    /// * `family` - The model's backend family, or `None` for an unknown local backend.
    /// * `model_bytes` - Size of the selected GGUF file.
    /// * `gpu_name` - Preferred ggml device name, such as Metal's `MTL0`.
    ///
    /// # Returns
    /// Bytes needed for model registrations and typical dictation workspace.
    /// Longer audio can exceed this estimate. See docs/dev/memory.md.
    pub fn reload_gpu_required_bytes(
        family: Option<Self>,
        model_bytes: u64,
        gpu_name: Option<&str>,
    ) -> u64 {
        let (model_views, workspace) = match family {
            Some(Self::Qwen3) => {
                // On Metal the main model and audio tower each register a full-file mmap view.
                let views = if gpu_name.is_some_and(|name| name.starts_with("MTL")) {
                    2
                } else {
                    1
                };
                // Qwen Q8_0 CUDA/Vulkan runs needed more than one GiB beyond weights.
                (views, 2 << 30)
            }
            // Unknown local backends keep the standard one-GiB workspace estimate.
            Some(Self::Parakeet) | Some(Self::CohereV2) | None => (1, 1 << 30),
        };
        model_bytes
            .saturating_mul(model_views)
            .saturating_add(workspace)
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
        let expected = [
            (BackendFamily::Parakeet, "parakeet", false, false, false),
            (BackendFamily::Qwen3, "qwen3", true, true, false),
            (BackendFamily::CohereV2, "cohere_v2", false, false, true),
        ];
        assert_eq!(
            BackendFamily::ALL,
            expected.map(|(family, ..)| family),
            "ALL must list every family"
        );
        for (family, name, context, readiness, loader_backend) in expected {
            assert_eq!(family.as_crispasr_str(), name);
            assert_eq!(BackendFamily::from_crispasr_str(name), Some(family));
            assert_eq!(family.supports_prior_context(), context, "{family}");
            assert_eq!(family.needs_readiness_probe(), readiness, "{family}");
            assert_eq!(family.reports_loader_backend(), loader_backend, "{family}");
        }
        assert_eq!(BackendFamily::from_crispasr_str("whisper"), None);
    }

    #[test]
    fn check_controls_reports_first_mismatch_in_request_order() {
        use BackendFamily::{CohereV2, Parakeet, Qwen3};
        let qwen = "Qwen controls require a Qwen3-ASR model";
        let cohere = "Cohere controls require a Cohere Transcribe 2 model";
        let message = |requested: &[BackendFamily], model, detected| {
            BackendFamily::check_controls(requested, model, detected)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(message(&[Qwen3], Some(Parakeet), None), qwen);
        assert_eq!(
            message(&[Qwen3], Some(Parakeet), Some("parakeet")),
            format!("{qwen} (detected parakeet)")
        );
        assert_eq!(message(&[Qwen3, CohereV2], Some(CohereV2), None), qwen);
        assert_eq!(
            message(&[CohereV2], None, Some("whisper")),
            format!("{cohere} (detected whisper)")
        );
        assert!(BackendFamily::check_controls(&[], Some(Parakeet), None).is_ok());
        assert!(BackendFamily::check_controls(&[Parakeet], Some(Qwen3), None).is_ok());
        assert!(BackendFamily::check_controls(&[Qwen3, CohereV2], Some(Qwen3), None).is_err());
        assert!(BackendFamily::check_controls(&[Qwen3], Some(Qwen3), Some("qwen3")).is_ok());
    }

    #[test]
    fn reload_estimate_counts_qwen_workspace_and_metal_views() {
        let model_bytes = 2390 * 1_048_576;
        let qwen = |gpu| {
            BackendFamily::reload_gpu_required_bytes(Some(BackendFamily::Qwen3), model_bytes, gpu)
        };
        assert_eq!(qwen(Some("MTL0")), 2 * model_bytes + (2 << 30));
        assert_eq!(qwen(Some("CUDA0")), model_bytes + (2 << 30));
        assert_eq!(qwen(Some("Vulkan0")), qwen(Some("CUDA0")));
        for family in [
            Some(BackendFamily::Parakeet),
            Some(BackendFamily::CohereV2),
            None,
        ] {
            for gpu in [None, Some("MTL0"), Some("CUDA0")] {
                assert_eq!(
                    BackendFamily::reload_gpu_required_bytes(family, model_bytes, gpu),
                    model_bytes + (1 << 30),
                    "{family:?} {gpu:?}"
                );
            }
        }
    }
}
