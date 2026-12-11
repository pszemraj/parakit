//! Original Hugging Face checkpoint conversion for the named model presets.

use super::net::{HF_ENDPOINT_ENV, HF_TOKEN_ENV};
use super::{
    acquire_artifact_lock, clean_model_intermediate, convert_f16, ensure_q8, find_quantizers,
    preset_cache_path, python_with_imports, run_command, tool_path, FetchOptions,
};
use crate::models::{BackendFamily, CheckpointSource, ModelPreset};
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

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
    let (repo, revision) = match preset.checkpoint_source() {
        CheckpointSource::Hub { repo, revision } => (repo, revision),
        CheckpointSource::HostedOnly => bail!(
            "{preset} source rebuilding is not available; use its hosted Q8_0 or --quantize q6_k"
        ),
        CheckpointSource::OfficialNemo => {
            bail!("Parakeet v3 source conversion uses the existing NVIDIA .nemo workflow")
        }
    };
    let q8 = preset_cache_path(models_dir, preset);
    let dest_dir = q8.parent().expect("preset cache parent");
    std::fs::create_dir_all(dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;
    let f16 = f16_path(&q8);
    let _lock = acquire_artifact_lock(&q8)?;
    let stage_view = stages_checkpoint_view(preset.backend());
    let cached_q8 = !options.force && q8.is_file();
    let convert = !cached_q8 && (options.force || !f16.is_file());
    if stage_view && !convert {
        warn_on_staging_cleanup(clear_interrupted_view(dest_dir, checkpoint_dir));
    }
    if cached_q8 {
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
    if convert {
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
        let mut imports = imports.to_owned();
        if checkpoint_dir.is_none() {
            imports.push_str(", huggingface_hub");
        }
        let python = python_with_imports(&imports)?;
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
        let view = if stage_view {
            cohere_checkpoint_view(checkpoint, dest_dir)?
        } else {
            None
        };
        let staged = view.as_ref().map(|view| view.path().join(VIEW_MARKER));
        let checkpoint = staged.as_deref().unwrap_or(checkpoint);
        let result = convert_f16(input_flag, checkpoint, &f16, &python, &converter, options);
        if let Some(view) = view {
            warn_on_staging_cleanup(view.close().context("remove staged Cohere checkpoint"));
        }
        result?;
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

// Staging exists because the published Cohere checkpoints give the alignment
// head sizes under short keys (`alignment_head_config.vocab_size`, `hidden_size`,
// `kernel_size`) while the pinned converter reads only the prefixed names. The
// view carries a config with those aliases added. Delete it, and pass the
// checkpoint straight to the converter, once the pinned converter accepts the
// short `alignment_head_config` keys.
const VIEW_DIR: &str = ".cohere-input";
const VIEW_MARKER: &str = ".parakit-staging";

// The destination lock serializes source fetches for this artifact. Recover
// staging left by a process that exited before it could run cleanup.
fn clear_interrupted_view(dest_dir: &Path, checkpoint: Option<&Path>) -> Result<()> {
    let view = dest_dir.join(VIEW_DIR);
    let metadata = match fs::symlink_metadata(&view) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("inspect {}", view.display())),
    };
    if !metadata.file_type().is_dir() {
        return Ok(());
    }
    let resolved = view.canonicalize()?;
    if checkpoint
        .and_then(|input| input.canonicalize().ok())
        .is_some_and(|input| input.starts_with(&resolved))
    {
        bail!(
            "checkpoint is inside Parakit's staging directory: {}",
            view.display()
        );
    }
    let marker = view.join(VIEW_MARKER);
    let marked = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata.file_type().is_dir(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error).with_context(|| format!("inspect {}", marker.display())),
    };
    if marked {
        // The marker contains the staged files and can only disappear after them.
        fs::remove_dir_all(&marker)
            .with_context(|| format!("clear staged input in {}", marker.display()))?;
    } else if fs::read_dir(&view)?.next().is_some() {
        return Ok(());
    }
    // An interruption before marking or after removing the marker leaves the view empty.
    fs::remove_dir(&view).with_context(|| format!("remove {}", view.display()))
}

fn warn_on_staging_cleanup(result: Result<()>) {
    if let Err(error) = result {
        let _ = writeln!(
            io::stderr(),
            "parakit: warning: temporary Cohere input cleanup failed: {error:#}"
        );
    }
}

// The published checkpoints name these sizes within the alignment head.
// The pinned converter reads their older, prefixed names instead.
fn cohere_checkpoint_view(checkpoint: &Path, dest_dir: &Path) -> Result<Option<TempDir>> {
    let config_path = checkpoint.join("config.json");
    let mut config: serde_json::Value = serde_json::from_slice(
        &fs::read(&config_path).with_context(|| format!("read {}", config_path.display()))?,
    )
    .with_context(|| format!("parse {}", config_path.display()))?;
    let mut changed = false;
    for (short, prefixed) in [
        ("vocab_size", "word_timestamp_vocab_size"),
        ("hidden_size", "word_boundary_hidden_size"),
        ("kernel_size", "word_boundary_kernel_size"),
    ] {
        let head = &config["alignment_head_config"];
        if config.get(prefixed).is_none() && head.get(prefixed).is_none() {
            if let Some(size) = head.get(short) {
                config[prefixed] = size.clone();
                changed = true;
            }
        }
    }
    if !changed {
        warn_on_staging_cleanup(clear_interrupted_view(dest_dir, Some(checkpoint)));
        return Ok(None);
    }

    clear_interrupted_view(dest_dir, Some(checkpoint))?;
    let view = tempfile::Builder::new()
        .prefix(VIEW_DIR)
        .rand_bytes(0)
        .tempdir_in(dest_dir)
        .with_context(|| format!("stage Cohere checkpoint in {}", dest_dir.display()))?;
    let staged = view.path().join(VIEW_MARKER);
    fs::create_dir(&staged)?;
    let staged_config = staged.join("config.json");
    fs::write(&staged_config, serde_json::to_vec(&config)?)
        .with_context(|| format!("write {}", staged_config.display()))?;
    for name in [
        "model.safetensors",
        "tokenizer.json",
        "processor_config.json",
        "generation_config.json",
    ] {
        let source = checkpoint.join(name);
        let resolved = source
            .canonicalize()
            .with_context(|| format!("resolve {}", source.display()))?;
        let dest = staged.join(name);
        // Do not give cleanup a hard link to a Windows read-only source file.
        let read_only = cfg!(windows) && resolved.metadata()?.permissions().readonly();
        if read_only || fs::hard_link(&resolved, &dest).is_err() {
            // A fresh destination keeps writable permissions even for a read-only source.
            let copy = || -> io::Result<()> {
                io::copy(
                    &mut fs::File::open(&resolved)?,
                    &mut fs::File::create_new(&dest)?,
                )?;
                Ok(())
            };
            copy().with_context(|| format!("stage {}", source.display()))?;
        }
    }
    Ok(Some(view))
}

// The conversion's local F16 sits beside the Q8_0 and is deliberately not the
// hosted F16 named by `Q6Artifact::Quantize`, so the two never share a path.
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

// Only Cohere checkpoints need the aliased-config view described at `VIEW_DIR`.
fn stages_checkpoint_view(backend: BackendFamily) -> bool {
    match backend {
        BackendFamily::Parakeet | BackendFamily::Qwen3 => false,
        BackendFamily::CohereV2 => true,
    }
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
    fn cohere_checkpoint_view_adds_missing_aliases_without_changing_source() {
        let root =
            crate::test_support::fixture_root("parakit-fetch-tests", "cohere-checkpoint-view");
        let checkpoint = root.join("original");
        fs::create_dir(&checkpoint).unwrap();
        for name in [
            "model.safetensors",
            "tokenizer.json",
            "processor_config.json",
            "generation_config.json",
        ] {
            fs::write(checkpoint.join(name), name).unwrap();
        }
        let config_path = checkpoint.join("config.json");
        let original = serde_json::json!({
            "vocab_size": 16384,
            "word_boundary_hidden_size": 128,
            "alignment_head_config": {
                "vocab_size": 14965,
                "hidden_size": 256,
                "kernel_size": 5,
            },
        });
        let original_bytes = serde_json::to_vec(&original).unwrap();
        fs::write(&config_path, &original_bytes).unwrap();

        let view = cohere_checkpoint_view(&checkpoint, &root).unwrap().unwrap();
        let staged_dir = view.path().join(VIEW_MARKER);
        let staged: serde_json::Value =
            serde_json::from_slice(&fs::read(staged_dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(staged["vocab_size"], 16384);
        assert_eq!(staged["word_timestamp_vocab_size"], 14965);
        assert_eq!(staged["word_boundary_hidden_size"], 128);
        assert_eq!(staged["word_boundary_kernel_size"], 5);
        assert_eq!(
            fs::read(staged_dir.join("model.safetensors")).unwrap(),
            b"model.safetensors"
        );
        let interrupted = view.path().to_owned();
        drop(view);
        assert!(!interrupted.exists());
        assert_eq!(fs::read(&config_path).unwrap(), original_bytes);
        assert_eq!(
            fs::read(checkpoint.join("model.safetensors")).unwrap(),
            b"model.safetensors"
        );

        fs::create_dir(&interrupted).unwrap();
        let marker = interrupted.join(VIEW_MARKER);
        fs::create_dir(&marker).unwrap();
        fs::write(marker.join("model.safetensors"), b"staged").unwrap();
        assert!(clear_interrupted_view(&root, Some(&interrupted)).is_err());
        assert!(marker.join("model.safetensors").is_file());
        clear_interrupted_view(&root, Some(&checkpoint)).unwrap();
        assert!(!interrupted.exists());
        assert_eq!(fs::read(config_path).unwrap(), original_bytes);

        fs::create_dir(&interrupted).unwrap();
        clear_interrupted_view(&root, Some(&checkpoint)).unwrap();
        assert!(!interrupted.exists());

        fs::create_dir(&interrupted).unwrap();
        fs::write(interrupted.join("user-file"), b"keep").unwrap();
        fs::write(&marker, b"stray").unwrap();
        clear_interrupted_view(&root, Some(&checkpoint)).unwrap();
        assert_eq!(fs::read(interrupted.join("user-file")).unwrap(), b"keep");
        assert_eq!(fs::read(&marker).unwrap(), b"stray");

        #[cfg(unix)]
        {
            let moved = root.join("moved");
            fs::rename(&interrupted, &moved).unwrap();
            fs::remove_file(moved.join(VIEW_MARKER)).unwrap();
            fs::create_dir(moved.join(VIEW_MARKER)).unwrap();
            std::os::unix::fs::symlink(moved.canonicalize().unwrap(), &interrupted).unwrap();
            clear_interrupted_view(&root, Some(&checkpoint)).unwrap();
            assert_eq!(fs::read(moved.join("user-file")).unwrap(), b"keep");
            assert!(moved.join(VIEW_MARKER).is_dir());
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
            let CheckpointSource::Hub { repo: actual, .. } = preset.checkpoint_source() else {
                panic!("{preset:?}: expected a Hugging Face checkpoint");
            };
            assert_eq!(actual, repo);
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
        assert_eq!(
            ModelPreset::ParakeetV3.checkpoint_source(),
            CheckpointSource::OfficialNemo
        );
    }

    #[test]
    fn presets_without_a_hub_checkpoint_report_their_own_source_route() {
        let models_dir = Path::new("unused-models-dir");
        for (preset, expected) in [
            (
                ModelPreset::ParakeetV2,
                "parakeet-v2 source rebuilding is not available; use its hosted Q8_0 or --quantize q6_k",
            ),
            (
                ModelPreset::ParakeetV3,
                "Parakeet v3 source conversion uses the existing NVIDIA .nemo workflow",
            ),
        ] {
            let error = run(
                &options(preset, false),
                "https://example.invalid",
                None,
                preset,
                None,
                false,
                models_dir,
            )
            .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        assert!(!models_dir.exists());
    }

    #[test]
    fn source_conversion_f16_names_match_the_installed_layout() {
        // Literals pin the layout; do not derive them from the preset accessors.
        // The F16 sits beside the hosted Q8_0 path of the same preset.
        for (preset, f16) in [
            (ModelPreset::Qwen3Asr06b, "qwen3-asr-0.6b-f16.gguf"),
            (ModelPreset::Qwen3Asr17b, "qwen3-asr-1.7b-f16.gguf"),
            (
                ModelPreset::CohereTranscribe2Nano,
                "cohere-transcribe-2-nano-f16.gguf",
            ),
            (
                ModelPreset::CohereTranscribe2,
                "cohere-transcribe-2-f16.gguf",
            ),
            (ModelPreset::ParakeetUltra, "parakeet-ultra-f16.gguf"),
            (ModelPreset::ParakeetRedux, "parakeet-redux-f16.gguf"),
        ] {
            let q8 = preset_cache_path(Path::new("models"), preset);
            let f16_path = f16_path(&q8);
            assert_eq!(f16_path.file_name().unwrap(), f16, "{preset:?}");
            assert_eq!(f16_path.parent(), q8.parent(), "{preset:?}");
            assert!(
                matches!(preset.checkpoint_source(), CheckpointSource::Hub { .. }),
                "{preset:?}"
            );
        }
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
            let checkpoint = if preset.backend() == BackendFamily::CohereV2 {
                let view = q8.parent().unwrap().join(VIEW_DIR);
                fs::create_dir(&view).unwrap();
                fs::write(view.join(VIEW_MARKER), []).unwrap();
                fs::write(view.join("config.json"), b"checkpoint input").unwrap();
                view
            } else {
                root.join("missing-checkpoint")
            };
            for keep_f16 in [true, false] {
                assert_eq!(
                    run(
                        &options(preset, false),
                        "https://example.invalid",
                        None,
                        preset,
                        Some(&checkpoint),
                        keep_f16,
                        &root
                    )
                    .unwrap(),
                    q8
                );
                assert_eq!(f16.exists(), keep_f16);
            }
            if preset.backend() == BackendFamily::CohereV2 {
                assert_eq!(
                    fs::read(checkpoint.join("config.json")).unwrap(),
                    b"checkpoint input"
                );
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
