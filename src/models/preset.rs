//! Named model presets, their hosted and source metadata, and model selection.

use super::family::BackendFamily;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// Weight format acquired for a named preset.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, clap::ValueEnum, serde::Deserialize)]
pub enum ModelQuantization {
    /// Use the provider's hosted Q8_0 artifact.
    #[default]
    #[value(name = "q8_0")]
    #[serde(rename = "q8_0")]
    Q8,
    /// Use a hosted Q6_K artifact when available, or quantize F16 locally.
    #[value(name = "q6_k")]
    #[serde(rename = "q6_k")]
    Q6K,
}

impl ModelQuantization {
    /// Return the spelling accepted by CLI and config.
    ///
    /// # Returns
    /// `q8_0` or `q6_k`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Q8 => "q8_0",
            Self::Q6K => "q6_k",
        }
    }
}

/// Hosted Q8_0 model choices supported by parakit.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    PartialEq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum ModelPreset {
    /// NVIDIA's English-only Parakeet v2 model.
    #[value(name = "parakeet-v2")]
    #[serde(rename = "parakeet-v2")]
    ParakeetV2,
    /// The original NVIDIA Parakeet v3 model.
    #[value(name = "parakeet-v3")]
    #[serde(rename = "parakeet-v3")]
    ParakeetV3,
    /// Qwen3-ASR with 0.6 billion parameters.
    #[value(name = "qwen3-asr-0.6b")]
    #[serde(rename = "qwen3-asr-0.6b")]
    Qwen3Asr06b,
    /// Qwen3-ASR with 1.7 billion parameters.
    #[value(name = "qwen3-asr-1.7b")]
    #[serde(rename = "qwen3-asr-1.7b")]
    Qwen3Asr17b,
    /// The default preset, Cohere Transcribe 2 Nano (450 million parameters).
    #[default]
    #[value(name = "cohere-transcribe-2-nano")]
    #[serde(rename = "cohere-transcribe-2-nano")]
    CohereTranscribe2Nano,
    /// Cohere Transcribe 2 with two billion parameters.
    #[value(name = "cohere-transcribe-2")]
    #[serde(rename = "cohere-transcribe-2")]
    CohereTranscribe2,
    /// Moondream's post-trained Parakeet v3 model.
    #[value(name = "parakeet-ultra")]
    #[serde(rename = "parakeet-ultra")]
    ParakeetUltra,
    /// Experimental Redux for testing only; no packed ternary acceleration.
    #[value(name = "parakeet-redux")]
    #[serde(rename = "parakeet-redux")]
    ParakeetRedux,
}

/// Where `parakit fetch --from-source` gets a preset's original checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckpointSource {
    /// No source rebuild exists; only the hosted GGUF can be fetched.
    HostedOnly,
    /// Rebuild from NVIDIA's official `.nemo` checkpoint.
    OfficialNemo,
    /// Convert a pinned Hugging Face checkpoint snapshot.
    Hub {
        /// Checkpoint repository as `owner/name`.
        repo: &'static str,
        /// Pinned checkpoint commit.
        revision: &'static str,
    },
}

/// How `--quantize q6_k` obtains a preset's Q6_K GGUF.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Q6Artifact {
    /// The provider hosts a Q6_K file with this name in the preset's repository.
    Hosted(&'static str),
    /// Download the hosted F16 GGUF and quantize it to Q6_K locally.
    Quantize {
        /// Hosted F16 file name; it also keys the Q6_K cache directory.
        f16_filename: &'static str,
        /// Local Q6_K output file name.
        q6_filename: &'static str,
    },
}

/// Hosted and original-checkpoint metadata for one named preset.
struct PresetMetadata {
    id: &'static str,
    repo: &'static str,
    filename: &'static str,
    q6: Q6Artifact,
    revision: &'static str,
    checkpoint: CheckpointSource,
    /// Keep the Q8_0 file at the cache root, the legacy Parakeet v3 location.
    root_cache: bool,
    backend: BackendFamily,
}

impl ModelPreset {
    /// # Returns
    /// The complete hosted/source recipe for this preset.
    const fn metadata(self) -> &'static PresetMetadata {
        match self {
            Self::ParakeetV2 => &PresetMetadata {
                id: "parakeet-v2",
                repo: "cstr/parakeet-tdt-0.6b-v2-GGUF",
                filename: "parakeet-tdt-0.6b-v2-q8_0.gguf",
                q6: Q6Artifact::Quantize {
                    f16_filename: "parakeet-tdt-0.6b-v2.gguf",
                    q6_filename: "parakeet-tdt-0.6b-v2-q6_k.gguf",
                },
                revision: "8878172f3c45ba231fac8cfd4aff2542b13bc875",
                checkpoint: CheckpointSource::HostedOnly,
                root_cache: false,
                backend: BackendFamily::Parakeet,
            },
            Self::ParakeetV3 => &PresetMetadata {
                id: "parakeet-v3",
                repo: "pszemraj/parakeet-tdt-0.6b-v3-gguf",
                filename: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
                q6: Q6Artifact::Quantize {
                    f16_filename: "parakeet-tdt-0.6b-v3-F16.gguf",
                    q6_filename: "parakeet-tdt-0.6b-v3-q6_k.gguf",
                },
                revision: "main",
                checkpoint: CheckpointSource::OfficialNemo,
                root_cache: true,
                backend: BackendFamily::Parakeet,
            },
            Self::Qwen3Asr06b => &PresetMetadata {
                id: "qwen3-asr-0.6b",
                repo: "cstr/qwen3-asr-0.6b-GGUF",
                filename: "qwen3-asr-0.6b-q8_0.gguf",
                q6: Q6Artifact::Quantize {
                    f16_filename: "qwen3-asr-0.6b.gguf",
                    q6_filename: "qwen3-asr-0.6b-q6_k.gguf",
                },
                revision: "58bd3202f835f46b24b17142cb503b0860c737a5",
                checkpoint: CheckpointSource::Hub {
                    repo: "Qwen/Qwen3-ASR-0.6B",
                    revision: "5eb144179a02acc5e5ba31e748d22b0cf3e303b0",
                },
                root_cache: false,
                backend: BackendFamily::Qwen3,
            },
            Self::Qwen3Asr17b => &PresetMetadata {
                id: "qwen3-asr-1.7b",
                repo: "cstr/qwen3-asr-1.7b-GGUF",
                filename: "qwen3-asr-1.7b-q8_0.gguf",
                q6: Q6Artifact::Quantize {
                    f16_filename: "qwen3-asr-1.7b-f16.gguf",
                    q6_filename: "qwen3-asr-1.7b-q6_k.gguf",
                },
                revision: "674df5d44b50a63e7102a18895ed20e3f91de301",
                checkpoint: CheckpointSource::Hub {
                    repo: "Qwen/Qwen3-ASR-1.7B",
                    revision: "7278e1e70fe206f11671096ffdd38061171dd6e5",
                },
                root_cache: false,
                backend: BackendFamily::Qwen3,
            },
            Self::CohereTranscribe2Nano => &PresetMetadata {
                id: "cohere-transcribe-2-nano",
                repo: "cstr/cohere-transcribe-2.0-nano-GGUF",
                filename: "cohere-transcribe-2-nano-q8_0.gguf",
                q6: Q6Artifact::Hosted("cohere-transcribe-2-nano-q6_k.gguf"),
                revision: "e6ea048e799a67d0d41085ccb48d72f34a6aaecb",
                checkpoint: CheckpointSource::Hub {
                    repo: "CohereLabs/cohere-transcribe-2.0-nano",
                    revision: "5c711e69110b7a9759876fe2e1ad4d831ab7bdc8",
                },
                root_cache: false,
                backend: BackendFamily::CohereV2,
            },
            Self::CohereTranscribe2 => &PresetMetadata {
                id: "cohere-transcribe-2",
                repo: "cstr/cohere-transcribe-2.0-GGUF",
                filename: "cohere-transcribe-2-q8_0.gguf",
                q6: Q6Artifact::Hosted("cohere-transcribe-2-q6_k.gguf"),
                revision: "22225efed010d41d55c7b6e188111088fab07be4",
                checkpoint: CheckpointSource::Hub {
                    repo: "CohereLabs/cohere-transcribe-2.0",
                    revision: "48365bd792a8542f8a833ee468c261106a9dc80d",
                },
                root_cache: false,
                backend: BackendFamily::CohereV2,
            },
            Self::ParakeetUltra => &PresetMetadata {
                id: "parakeet-ultra",
                repo: "cstr/parakeet-ultra-GGUF",
                filename: "parakeet-ultra-q8_0.gguf",
                q6: Q6Artifact::Quantize {
                    f16_filename: "parakeet-ultra-f16.gguf",
                    q6_filename: "parakeet-ultra-q6_k.gguf",
                },
                revision: "252cd632a21e98ba5edbdeb61c7274d01c54cb73",
                checkpoint: CheckpointSource::Hub {
                    repo: "moondream/parakeet-ultra",
                    revision: "73175eb7aeb0d82f1e2a6b53b3aabc10a90bcd0b",
                },
                root_cache: false,
                backend: BackendFamily::Parakeet,
            },
            Self::ParakeetRedux => &PresetMetadata {
                id: "parakeet-redux",
                repo: "cstr/parakeet-redux-GGUF",
                filename: "parakeet-redux-q8_0.gguf",
                q6: Q6Artifact::Quantize {
                    f16_filename: "parakeet-redux-f16.gguf",
                    q6_filename: "parakeet-redux-q6_k.gguf",
                },
                revision: "3f288b7fb33caff80f1424bd5ea1cecaf9808209",
                checkpoint: CheckpointSource::Hub {
                    repo: "moondream/parakeet-redux",
                    revision: "2bf128600aac4b16946f7ed8372e56117fe5e23b",
                },
                root_cache: false,
                backend: BackendFamily::Parakeet,
            },
        }
    }

    /// Return the spelling accepted by the CLI and configuration file.
    ///
    /// # Returns
    ///
    /// The preset's stable identifier.
    pub const fn id(self) -> &'static str {
        self.metadata().id
    }

    /// Return the Hugging Face repository that hosts this preset's GGUF.
    ///
    /// # Returns
    ///
    /// The hosted artifact's `owner/repo` identifier.
    pub const fn repo(self) -> &'static str {
        self.metadata().repo
    }

    /// Return the exact hosted Q8_0 filename; presets never auto-select a quant.
    ///
    /// # Returns
    ///
    /// The filename inside the hosted repository.
    pub const fn filename(self) -> &'static str {
        self.metadata().filename
    }

    /// Return how this preset's Q6_K GGUF is obtained.
    ///
    /// # Returns
    /// The hosted Q6_K file name, or the hosted F16 and local Q6_K names to quantize.
    pub const fn q6_artifact(self) -> Q6Artifact {
        self.metadata().q6
    }

    /// Return whether the hosted Q8_0 file lives at the cache root.
    ///
    /// # Returns
    /// `true` only for Parakeet v3's legacy flat location; other presets use a Hub cache directory.
    pub const fn uses_root_cache(self) -> bool {
        self.metadata().root_cache
    }

    /// Return the selected hosted artifact revision.
    ///
    /// # Returns
    /// A fixed provider commit for new presets, or the existing v3 `main`.
    pub const fn revision(self) -> &'static str {
        self.metadata().revision
    }

    /// Return where a source rebuild gets this preset's original checkpoint.
    ///
    /// # Returns
    ///
    /// A pinned Hugging Face checkpoint for Qwen, Cohere, and Moondream, NVIDIA's
    /// `.nemo` workflow for v3, and no source rebuild for v2.
    pub const fn checkpoint_source(self) -> CheckpointSource {
        self.metadata().checkpoint
    }

    /// Return the CrispASR backend expected for this preset.
    ///
    /// # Returns
    ///
    /// The inference backend family for this preset.
    pub const fn backend(self) -> BackendFamily {
        self.metadata().backend
    }
}

impl std::fmt::Display for ModelPreset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// A selected local GGUF or a named hosted model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelSelection {
    /// An explicit model file supplied by the user.
    Local(PathBuf),
    /// A hosted Q8_0 preset, downloaded when absent from the cache.
    Preset(ModelPreset),
}

/// Resolve CLI and configuration model fields without accessing the filesystem.
///
/// # Arguments
///
/// * `cli_model` - The CLI model path, if supplied.
/// * `cli_preset` - The CLI preset, if supplied.
/// * `config_model` - The configured model path, if supplied.
/// * `config_preset` - The configured preset, if supplied.
///
/// # Returns
///
/// The CLI selection, otherwise the configured selection, otherwise the default preset.
///
/// # Errors
///
/// Returns an error when either source supplies both a model path and a preset,
/// including malformed configuration overridden by a valid CLI selection.
pub fn resolve_model_selection(
    cli_model: Option<&Path>,
    cli_preset: Option<ModelPreset>,
    config_model: Option<&Path>,
    config_preset: Option<ModelPreset>,
) -> Result<ModelSelection> {
    if cli_model.is_some() && cli_preset.is_some() {
        anyhow::bail!("--model and --model-preset cannot be used together");
    }
    if config_model.is_some() && config_preset.is_some() {
        anyhow::bail!("daemon.model and daemon.model_preset cannot be set together");
    }
    Ok(cli_model
        .map(|path| ModelSelection::Local(path.to_path_buf()))
        .or_else(|| cli_preset.map(ModelSelection::Preset))
        .or_else(|| config_model.map(|path| ModelSelection::Local(path.to_path_buf())))
        .or_else(|| config_preset.map(ModelSelection::Preset))
        .unwrap_or(ModelSelection::Preset(ModelPreset::default())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn preset_names_round_trip_and_artifacts_follow_acquisition_policy() {
        let pinned_revision = |revision: &str| {
            revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        };
        let repo_path = |repo: &str| {
            repo.split_once('/').is_some_and(|(owner, name)| {
                !owner.is_empty() && !name.is_empty() && !name.contains('/')
            })
        };
        let mut names = std::collections::HashSet::new();
        for &preset in ModelPreset::value_variants() {
            let id = preset.id();
            assert!(names.insert(id), "duplicate preset id: {id}");
            assert_eq!(ModelPreset::from_str(id, false).unwrap(), preset);
            assert_eq!(
                serde_json::from_str::<ModelPreset>(&format!("\"{id}\"")).unwrap(),
                preset
            );
            assert_eq!(serde_json::to_string(&preset).unwrap(), format!("\"{id}\""));
            assert_eq!(preset.to_string(), id);
            assert!(repo_path(preset.repo()), "{id}: hosted repository");
            assert!(
                preset
                    .filename()
                    .to_ascii_lowercase()
                    .ends_with("-q8_0.gguf"),
                "{id}: hosted artifact must be Q8_0"
            );
            let backend = match preset {
                ModelPreset::Qwen3Asr06b | ModelPreset::Qwen3Asr17b => BackendFamily::Qwen3,
                ModelPreset::CohereTranscribe2Nano | ModelPreset::CohereTranscribe2 => {
                    BackendFamily::CohereV2
                }
                _ => BackendFamily::Parakeet,
            };
            assert_eq!(preset.backend(), backend);
            match preset.q6_artifact() {
                Q6Artifact::Hosted(filename) => {
                    assert!(
                        filename.ends_with("-q6_k.gguf"),
                        "{id}: hosted Q6_K filename"
                    );
                    assert_eq!(backend, BackendFamily::CohereV2, "{id}: hosted Q6_K family");
                }
                Q6Artifact::Quantize {
                    f16_filename,
                    q6_filename,
                } => {
                    assert_ne!(
                        backend,
                        BackendFamily::CohereV2,
                        "{id}: hosted Q6_K missing"
                    );
                    assert!(f16_filename.ends_with(".gguf"), "{id}: hosted F16 filename");
                    assert!(
                        q6_filename.ends_with("-q6_k.gguf"),
                        "{id}: local Q6_K filename"
                    );
                }
            }
            assert_eq!(
                preset.uses_root_cache(),
                preset == ModelPreset::ParakeetV3,
                "{id}: only Parakeet v3 keeps its Q8_0 at the cache root"
            );
            if preset == ModelPreset::ParakeetV3 {
                assert_eq!(preset.revision(), "main");
            } else {
                assert!(pinned_revision(preset.revision()), "{id}: hosted revision");
            }
            match preset.checkpoint_source() {
                CheckpointSource::HostedOnly => assert_eq!(preset, ModelPreset::ParakeetV2),
                CheckpointSource::OfficialNemo => assert_eq!(preset, ModelPreset::ParakeetV3),
                CheckpointSource::Hub { repo, revision } => {
                    assert!(repo_path(repo), "{id}: original checkpoint repository");
                    assert!(
                        pinned_revision(revision),
                        "{id}: original checkpoint revision"
                    );
                }
            }
        }
        for unknown in ["qwen3", "parakeet", "Qwen3Asr06b", "qwen3-asr-0.6b-q4"] {
            assert!(ModelPreset::from_str(unknown, false).is_err());
            assert!(serde_json::from_str::<ModelPreset>(&format!("\"{unknown}\"")).is_err());
        }
    }

    #[test]
    fn selection_uses_cli_then_config_then_cohere_nano_default() {
        let cli_path = Path::new("cli.gguf");
        let config_path = Path::new("config.gguf");
        assert_eq!(
            resolve_model_selection(None, None, None, None).unwrap(),
            ModelSelection::Preset(ModelPreset::CohereTranscribe2Nano)
        );
        assert_eq!(
            resolve_model_selection(None, None, Some(config_path), None).unwrap(),
            ModelSelection::Local(config_path.to_path_buf())
        );
        assert_eq!(
            resolve_model_selection(None, None, None, Some(ModelPreset::ParakeetUltra)).unwrap(),
            ModelSelection::Preset(ModelPreset::ParakeetUltra)
        );
        assert_eq!(
            resolve_model_selection(Some(cli_path), None, None, Some(ModelPreset::ParakeetUltra))
                .unwrap(),
            ModelSelection::Local(cli_path.to_path_buf())
        );
        assert_eq!(
            resolve_model_selection(
                None,
                Some(ModelPreset::Qwen3Asr17b),
                Some(config_path),
                None
            )
            .unwrap(),
            ModelSelection::Preset(ModelPreset::Qwen3Asr17b)
        );
        assert_eq!(
            resolve_model_selection(Some(cli_path), None, Some(config_path), None).unwrap(),
            ModelSelection::Local(cli_path.to_path_buf())
        );
    }

    #[test]
    fn same_source_conflicts_fail_even_when_cli_overrides_config() {
        let path = Path::new("model.gguf");
        assert!(
            resolve_model_selection(Some(path), Some(ModelPreset::ParakeetV3), None, None)
                .unwrap_err()
                .to_string()
                .contains("--model-preset")
        );
        for (cli_path, cli_preset) in [
            (None, None),
            (Some(path), None),
            (None, Some(ModelPreset::Qwen3Asr06b)),
        ] {
            assert!(resolve_model_selection(
                cli_path,
                cli_preset,
                Some(path),
                Some(ModelPreset::ParakeetUltra)
            )
            .unwrap_err()
            .to_string()
            .contains("daemon.model_preset"));
        }
    }
}
