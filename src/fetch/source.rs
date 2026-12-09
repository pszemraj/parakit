//! Original Hugging Face checkpoint conversion for the named model presets.

use super::{
    acquire_artifact_lock, clean_model_intermediate, convert_f16, ensure_q8, find_quantizers,
    preset_cache_path, python_with_imports, run_command, tool_path, FetchOptions,
};
use crate::model::{BackendFamily, ModelPreset, HF_ENDPOINT_ENV, HF_TOKEN_ENV};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Convert a preset's original checkpoint and quantize its F16 GGUF to Q8_0.
///
/// # Arguments
///
/// * `options` - Force, verbosity, and source settings for this transaction.
/// * `endpoint` - Resolved Hugging Face endpoint, including mirror overrides.
/// * `token` - Optional bearer token passed through the downloader's environment.
/// * `preset` - Named model whose original checkpoint is converted.
/// * `checkpoint_dir` - Optional user-owned snapshot, read without modification.
/// * `keep_f16` - Retain the intermediate F16 model after the Q8_0 model is ready.
/// * `models_dir` - Cache root for model artifacts and downloaded checkpoints.
///
/// # Returns
///
/// The same cached Q8_0 path used by the hosted preset workflow.
///
/// # Errors
///
/// Reports unsupported presets, missing tools or dependencies, invalid local
/// checkpoint paths, and download, conversion, quantization, or filesystem errors.
///
/// # Panics
///
/// Panics if the built-in preset cache path has no parent directory.
pub(super) fn run(
    options: &FetchOptions,
    endpoint: &str,
    token: Option<&str>,
    preset: ModelPreset,
    checkpoint_dir: Option<&Path>,
    keep_f16: bool,
    models_dir: &Path,
) -> Result<PathBuf> {
    let repo = preset
        .source_repo()
        .context("Parakeet v3 source conversion uses the existing NVIDIA .nemo workflow")?;
    let q8 = preset_cache_path(models_dir, preset);
    let dest_dir = q8.parent().expect("preset cache parent");
    std::fs::create_dir_all(dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;
    let f16 = f16_path(&q8);
    let _lock = acquire_artifact_lock(&q8)?;
    if !options.force && q8.is_file() {
        options.verbose_status(format_args!(
            "parakit: using cached model: {}",
            q8.display()
        ));
        if !keep_f16 {
            clean_model_intermediate(&f16);
        }
        return Ok(q8);
    }

    let quantizers = find_quantizers()?;
    if options.force || !f16.is_file() {
        let revision = preset.source_revision().expect("source preset revision");
        let downloaded_dir = models_dir
            .join("checkpoints")
            .join(preset.id())
            .join(revision);
        let checkpoint = checkpoint_dir.unwrap_or(&downloaded_dir);
        if checkpoint_dir.is_some() && !checkpoint.is_dir() {
            bail!(
                "checkpoint path is not a directory: {}",
                checkpoint.display()
            );
        }
        let (converter, input_flag, imports) = converter_recipe(preset.backend());
        let converter = tool_path(converter)?;
        let python = conversion_python(imports, checkpoint_dir.is_none())?;
        if checkpoint_dir.is_none() {
            let downloader = tool_path("download_asr_checkpoint.py")?;
            options.status(format_args!("parakit: downloading checkpoint {repo}"));
            let mut command = Command::new(&python);
            command
                .arg(downloader)
                .arg(repo)
                .arg(checkpoint)
                .arg("--revision")
                .arg(revision)
                .env(HF_ENDPOINT_ENV, endpoint)
                .env(HF_TOKEN_ENV, token.unwrap_or(""));
            if options.force {
                command.arg("--force");
            }
            if options.quiet {
                command
                    .stdout(Stdio::null())
                    .env("HF_HUB_DISABLE_PROGRESS_BARS", "1");
            }
            run_command(&mut command, "download original Hugging Face checkpoint")?;
        }
        convert_f16(input_flag, checkpoint, &f16, &python, &converter, options)?;
    } else {
        options.status(format_args!(
            "parakit: using cached F16 GGUF: {}",
            f16.display()
        ));
    }
    ensure_q8(&f16, &q8, &quantizers, options)?;
    if !keep_f16 {
        clean_model_intermediate(&f16);
    }
    Ok(q8)
}

fn f16_path(q8: &Path) -> PathBuf {
    let filename = q8.file_name().expect("preset filename").to_string_lossy();
    q8.with_file_name(filename.replace("-q8_0.gguf", "-f16.gguf"))
}

fn converter_recipe(backend: BackendFamily) -> (&'static str, &'static str, &'static str) {
    match backend {
        BackendFamily::Parakeet => (
            "convert-parakeet-to-gguf.py",
            "--hf",
            "import gguf, numpy, torch, safetensors, sentencepiece, yaml, librosa",
        ),
        BackendFamily::Qwen3 => (
            "convert-qwen3-asr-to-gguf.py",
            "--input",
            "import gguf, numpy, torch, safetensors",
        ),
        BackendFamily::CohereV2 => (
            "convert-cohere-asr-v2-to-gguf.py",
            "--model-dir",
            "import gguf, numpy",
        ),
    }
}

fn conversion_python(imports: &str, download: bool) -> Result<PathBuf> {
    let mut imports = imports.to_owned();
    if download {
        imports.push_str(", huggingface_hub");
    }
    python_with_imports(
        &imports,
        "Checkpoint conversion requires Python dependencies. Install with: pip install -r scripts/requirements-convert.txt",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::FetchSource;

    fn options(preset: ModelPreset, force: bool) -> FetchOptions {
        FetchOptions {
            force,
            quiet: true,
            verbose: false,
            source: FetchSource::PresetSource {
                preset,
                checkpoint_dir: None,
                keep_f16: false,
            },
        }
    }

    #[test]
    fn source_presets_map_to_original_checkpoints_and_family_converters() {
        for (preset, repo, converter, input_flag) in [
            (
                ModelPreset::Qwen3Asr06b,
                "Qwen/Qwen3-ASR-0.6B",
                "convert-qwen3-asr-to-gguf.py",
                "--input",
            ),
            (
                ModelPreset::Qwen3Asr17b,
                "Qwen/Qwen3-ASR-1.7B",
                "convert-qwen3-asr-to-gguf.py",
                "--input",
            ),
            (
                ModelPreset::CohereTranscribe2Nano,
                "CohereLabs/cohere-transcribe-2.0-nano",
                "convert-cohere-asr-v2-to-gguf.py",
                "--model-dir",
            ),
            (
                ModelPreset::CohereTranscribe2,
                "CohereLabs/cohere-transcribe-2.0",
                "convert-cohere-asr-v2-to-gguf.py",
                "--model-dir",
            ),
            (
                ModelPreset::ParakeetUltra,
                "moondream/parakeet-ultra",
                "convert-parakeet-to-gguf.py",
                "--hf",
            ),
            (
                ModelPreset::ParakeetRedux,
                "moondream/parakeet-redux",
                "convert-parakeet-to-gguf.py",
                "--hf",
            ),
        ] {
            assert_eq!(preset.source_repo(), Some(repo));
            let (script, flag, _) = converter_recipe(preset.backend());
            assert_eq!((script, flag), (converter, input_flag));
            let q8 = preset_cache_path(Path::new("models"), preset);
            assert_eq!(
                f16_path(&q8).file_name().unwrap(),
                preset
                    .filename()
                    .replace("-q8_0.gguf", "-f16.gguf")
                    .as_str()
            );
        }
        assert_eq!(ModelPreset::ParakeetV3.source_repo(), None);
    }

    #[test]
    fn cached_source_models_skip_tools_network_and_supplied_checkpoint_checks() {
        let root = crate::test_support::fixture_root("parakit-fetch-tests", "source-presets-cache");
        for preset in [
            ModelPreset::Qwen3Asr06b,
            ModelPreset::Qwen3Asr17b,
            ModelPreset::CohereTranscribe2Nano,
            ModelPreset::CohereTranscribe2,
            ModelPreset::ParakeetUltra,
            ModelPreset::ParakeetRedux,
        ] {
            let q8 = preset_cache_path(&root, preset);
            std::fs::create_dir_all(q8.parent().unwrap()).unwrap();
            std::fs::write(&q8, b"existing Q8").unwrap();
            let f16 = f16_path(&q8);
            std::fs::write(&f16, b"existing F16").unwrap();
            for keep_f16 in [true, false] {
                assert_eq!(
                    run(
                        &options(preset, false),
                        "https://example.invalid",
                        None,
                        preset,
                        Some(Path::new("missing-checkpoint")),
                        keep_f16,
                        &root
                    )
                    .unwrap(),
                    q8
                );
                assert_eq!(f16.exists(), keep_f16);
            }
            assert_eq!(std::fs::read(&q8).unwrap(), b"existing Q8");
        }
    }

    #[test]
    fn conversion_and_quantization_clean_staging_and_preserve_existing_artifacts_on_failure() {
        let root =
            crate::test_support::fixture_root("parakit-fetch-tests", "source-presets-failure");
        let q8 = root.join("existing-q8.gguf");
        let f16 = root.join("existing-f16.gguf");
        std::fs::write(&q8, b"existing Q8").unwrap();
        std::fs::write(&f16, b"existing F16").unwrap();
        let fake_python = root.join(if cfg!(windows) {
            "fake-python.cmd"
        } else {
            "fake-python"
        });
        let converter = if cfg!(windows) {
            "@echo off\r\necho partial>\"%~5\"\r\necho %~2>\"%~5.flag\"\r\nexit /b "
        } else {
            "#!/bin/sh\n[ \"$#\" -gt 0 ] || exit 0\nprintf partial > \"$5\"\nprintf %s \"$2\" > \"$5.flag\"\nexit "
        };
        for input_flag in ["--nemo", "--hf", "--input", "--model-dir"] {
            for success in [false, true] {
                std::fs::write(&f16, b"existing F16").unwrap();
                crate::test_support::write_script_fixture(
                    &fake_python,
                    &format!("{converter}{}\n", u8::from(!success)),
                );
                assert_eq!(
                    convert_f16(
                        input_flag,
                        &root,
                        &f16,
                        &fake_python,
                        Path::new("converter.py"),
                        &options(ModelPreset::Qwen3Asr06b, true)
                    )
                    .is_ok(),
                    success
                );
                assert!(!f16.with_extension("gguf.converting").exists());
                assert_eq!(
                    std::fs::read_to_string(f16.with_extension("gguf.converting.flag"))
                        .unwrap()
                        .trim(),
                    input_flag
                );
                let contents = std::fs::read_to_string(&f16).unwrap();
                assert_eq!(
                    contents,
                    if success {
                        if cfg!(windows) {
                            "partial\r\n"
                        } else {
                            "partial"
                        }
                    } else {
                        "existing F16"
                    }
                );
            }
        }
        let quantizer = root.join(if cfg!(windows) {
            "fake-quantizer.cmd"
        } else {
            "fake-quantizer"
        });
        let quantizer_script = if cfg!(windows) {
            "@echo off\r\necho partial>\"%~2\"\r\nexit /b "
        } else {
            "#!/bin/sh\n[ \"$#\" -gt 0 ] || exit 0\nprintf partial > \"$2\"\nexit "
        };
        crate::test_support::write_script_fixture(&quantizer, &format!("{quantizer_script}1\n"));
        let options = options(ModelPreset::Qwen3Asr06b, true);
        assert!(ensure_q8(&f16, &q8, std::slice::from_ref(&quantizer), &options).is_err());
        assert!(!q8.with_extension("gguf.quantizing").exists());
        assert_eq!(std::fs::read(&q8).unwrap(), b"existing Q8");

        let blocked = root.join("destination.gguf");
        std::fs::create_dir(&blocked).unwrap();
        let existing = blocked.join("keep");
        std::fs::write(&existing, b"preserve destination").unwrap();
        crate::test_support::write_script_fixture(&fake_python, &format!("{converter}0\n"));
        crate::test_support::write_script_fixture(&quantizer, &format!("{quantizer_script}0\n"));
        let f16_publication = convert_f16(
            "--input",
            &root,
            &blocked,
            &fake_python,
            Path::new("converter.py"),
            &options,
        );
        let q8_publication = ensure_q8(&f16, &blocked, &[quantizer], &options);
        for (result, extension) in [
            (f16_publication, "gguf.converting"),
            (q8_publication, "gguf.quantizing"),
        ] {
            let error = result.unwrap_err();
            assert!(
                format!("{error:#}").contains("move completed model"),
                "{error:#}"
            );
            assert!(!blocked.with_extension(extension).exists());
            assert_eq!(std::fs::read(&existing).unwrap(), b"preserve destination");
        }
    }
}
