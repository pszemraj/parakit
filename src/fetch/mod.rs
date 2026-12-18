//! Model acquisition for `parakit fetch`: hosted model presets, a
//! source rebuild from original checkpoints, a Hugging Face repo (the private `hub` module),
//! or a direct URL.

mod hub;
mod net;
mod output;
mod source;

pub use hub::source_from_cli;

use crate::models::cache::models_dir;
use crate::models::{CheckpointSource, ModelPreset, ModelQuantization, Q6Artifact};
use anyhow::{anyhow, bail, Context, Result};
use fs2::FileExt;
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use std::env;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Direct download URL for the official `.nemo` checkpoint.
pub const OFFICIAL_NEMO_URL: &str =
    "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3/resolve/main/parakeet-tdt-0.6b-v3.nemo";
/// File name for the downloaded official NeMo checkpoint.
pub const NEMO_FILENAME: &str = "parakeet-tdt-0.6b-v3.nemo";
/// File name for the official `.nemo` flow's intermediate F16 GGUF at the cache root.
///
/// It is unrelated to the per-preset hosted F16 names in [`Q6Artifact::Quantize`]:
/// v3's hosted F16 has the same spelling but lives in its own Hub cache directory.
pub const F16_FILENAME: &str = "parakeet-tdt-0.6b-v3-F16.gguf";

/// The preset the official `.nemo` flow rebuilds; its Q8_0 path is the hosted v3 path.
const OFFICIAL_NEMO_PRESET: ModelPreset = ModelPreset::ParakeetV3;
const _: () = assert!(matches!(
    OFFICIAL_NEMO_PRESET.checkpoint_source(),
    CheckpointSource::OfficialNemo
));

/// Options for `parakit fetch`.
#[derive(Clone, Debug)]
pub struct FetchOptions {
    /// Ignore existing cache entries and rebuild all artifacts.
    pub force: bool,
    /// Suppress stdout status messages.
    pub quiet: bool,
    /// Print cache-hit diagnostics that are otherwise hidden.
    pub verbose: bool,
    /// Which acquisition path to use.
    pub source: FetchSource,
}

/// Model acquisition source for `parakit fetch`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FetchSource {
    /// Download the exact hosted Q8_0 artifact for a named model preset.
    Preset(ModelPreset),
    /// Download hosted Q6_K when available, or quantize the preset's F16 GGUF locally.
    PresetQ6(ModelPreset),
    /// Convert an original Hugging Face checkpoint and quantize it to Q8_0.
    PresetSource {
        /// Named model whose original checkpoint is converted.
        preset: ModelPreset,
        /// User-owned local snapshot; absent downloads into the model cache.
        checkpoint_dir: Option<PathBuf>,
        /// Keep the intermediate F16 GGUF after Q8_0 is ready.
        keep_f16: bool,
    },
    /// Rebuild Q8_0 locally from NVIDIA's official `.nemo` checkpoint.
    OfficialNemo {
        /// Keep the downloaded `.nemo` after the final Q8_0 model is produced.
        keep_nemo: bool,
        /// Keep the intermediate F16 GGUF after the final Q8_0 model is produced.
        keep_f16: bool,
    },
    /// Download a `.gguf` file out of a Hugging Face repo.
    HubRepo {
        /// `owner/repo`, without a `@revision` suffix.
        repo: String,
        /// Revision to fetch from. `None` defers to the Hub default (`main`).
        revision: Option<String>,
        /// Exact `rfilename` to select. `None` triggers automatic selection.
        file: Option<String>,
        /// User-supplied expected SHA256.
        sha256: Option<String>,
    },
    /// Download an arbitrary file by direct URL.
    Url {
        /// The URL to download.
        url: String,
        /// Expected SHA256; the only verification available for a URL source.
        sha256: Option<String>,
    },
}

/// Ensure the default hosted Q8_0 model is present in the cache.
///
/// # Arguments
///
/// * `quiet` - Suppress stdout status messages.
/// * `verbose` - Print cache-hit diagnostics when an existing model is used.
///
/// # Returns
///
/// The default preset's cached Q8_0 model path.
///
/// # Errors
///
/// Returns an error if the model cannot be downloaded, verified, or written
/// into the platform cache directory.
pub fn ensure_default_model_with_verbosity(quiet: bool, verbose: bool) -> Result<PathBuf> {
    ensure_preset_model_with_verbosity(
        None,
        ModelPreset::default(),
        ModelQuantization::Q8,
        quiet,
        verbose,
    )
}

/// Ensure a preset's selected precision is present in the cache.
///
/// # Arguments
///
/// * `cache_override` - Explicit model cache root, or `None` for the platform default.
/// * `preset` - The named hosted model to use.
/// * `quantization` - Q8_0 or Q6_K precision.
/// * `quiet` - Suppress stdout status messages.
/// * `verbose` - Print cache-hit diagnostics when an existing model is used.
///
/// # Returns
///
/// The preset's cached GGUF path, without any network request on a cache hit.
///
/// # Errors
///
/// Returns an error if the model cannot be downloaded or written to the cache.
pub fn ensure_preset_model_with_verbosity(
    cache_override: Option<&Path>,
    preset: ModelPreset,
    quantization: ModelQuantization,
    quiet: bool,
    verbose: bool,
) -> Result<PathBuf> {
    ensure_preset_model_with_quantization_guard(
        cache_override,
        preset,
        quantization,
        quiet,
        verbose,
        || Ok(()),
        None,
    )
}

/// Acquire a model, holding a caller-provided guard while quantizing locally.
///
/// # Arguments
///
/// * `cache_override` - Explicit model cache root, or `None` for the platform default.
/// * `preset` - The named hosted model to use.
/// * `quantization` - Q8_0 or Q6_K precision.
/// * `quiet` - Suppress stdout status messages.
/// * `verbose` - Print cache-hit diagnostics when an existing model is used.
/// * `begin_quantization` - Produce the guard before running the quantizer.
///   It is dropped after the quantized file is published or preparation fails.
/// * `cancelled` - Optional stop signal that terminates an in-flight quantizer.
///
/// # Returns
///
/// The preset's cached GGUF path.
///
/// # Errors
///
/// Returns an error if the guard rejects quantization or model acquisition fails.
pub fn ensure_preset_model_with_quantization_guard<G>(
    cache_override: Option<&Path>,
    preset: ModelPreset,
    quantization: ModelQuantization,
    quiet: bool,
    verbose: bool,
    begin_quantization: impl FnOnce() -> Result<G>,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<PathBuf> {
    acquire(
        cache_override,
        &FetchOptions {
            force: false,
            quiet,
            verbose,
            source: match quantization {
                ModelQuantization::Q8 => FetchSource::Preset(preset),
                ModelQuantization::Q6K => FetchSource::PresetQ6(preset),
            },
        },
        begin_quantization,
        cancelled,
    )
}

/// Run a model acquisition pipeline.
///
/// # Arguments
/// * `options` - Model source and fetch settings.
/// * `cache_override` - Explicit model cache root, or `None` for the platform default.
///
/// # Returns
///
/// The path to the model the requested [`FetchSource`] produced: the
/// preset cache path for [`FetchSource::Preset`] and [`FetchSource::PresetSource`],
/// original v3 Q8_0 path for [`FetchSource::OfficialNemo`], or the `hub/…`/`url/…`
/// cache path for [`FetchSource::HubRepo`]/[`FetchSource::Url`].
/// [`FetchSource::PresetQ6`] returns the hosted or locally quantized Q6_K path.
///
/// # Errors
///
/// Returns an error if the model cannot be looked up, downloaded, verified,
/// converted, quantized, or written into the selected cache directory.
pub fn run(options: FetchOptions, cache_override: Option<&Path>) -> Result<PathBuf> {
    let path = acquire(cache_override, &options, || Ok(()), None)?;
    options.ready(&path, cache_override);
    Ok(path)
}

fn acquire<G>(
    cache_override: Option<&Path>,
    options: &FetchOptions,
    begin_quantization: impl FnOnce() -> Result<G>,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<PathBuf> {
    let dir = models_dir(cache_override)?;
    let endpoint = net::resolve_endpoint();
    let token = net::resolve_token();
    match &options.source {
        FetchSource::Preset(preset) => run_preset(
            options,
            &endpoint,
            token.as_deref(),
            *preset,
            preset.filename(),
            &dir,
        ),
        FetchSource::PresetQ6(preset) => run_preset_q6(
            options,
            &endpoint,
            token.as_deref(),
            *preset,
            &dir,
            begin_quantization,
            cancelled,
        ),
        FetchSource::PresetSource {
            preset,
            checkpoint_dir,
            keep_f16,
        } => source::run(
            options,
            &endpoint,
            token.as_deref(),
            *preset,
            checkpoint_dir.as_deref(),
            *keep_f16,
            &dir,
        ),
        FetchSource::OfficialNemo {
            keep_nemo,
            keep_f16,
        } => run_official_nemo(
            options,
            &endpoint,
            token.as_deref(),
            *keep_nemo,
            *keep_f16,
            &dir,
        ),
        FetchSource::HubRepo { .. } => {
            hub::run_hub_repo(options, &endpoint, token.as_deref(), &dir)
        }
        FetchSource::Url { url, sha256 } => run_url(options, url, sha256.as_deref(), &dir),
    }
}

/// Return a preset's hosted Q8_0 cache path without accessing the filesystem.
///
/// # Arguments
/// * `models_dir` - Root model cache directory.
/// * `preset` - Preset whose artifact path is needed.
///
/// # Returns
/// The revision-specific Hub path, or the original top-level path for v3.
///
/// # Panics
/// Panics if a built-in preset repository is missing its owner component.
pub fn preset_cache_path(models_dir: &Path, preset: ModelPreset) -> PathBuf {
    hosted_preset_cache_path(models_dir, preset, preset.filename())
}

// Every built-in preset names its Hub repository as `owner/repo`.
fn preset_owner_repo(preset: ModelPreset) -> (&'static str, &'static str) {
    preset.repo().split_once('/').expect("preset owner/repo")
}

fn hosted_preset_cache_path(models_dir: &Path, preset: ModelPreset, filename: &str) -> PathBuf {
    if preset.uses_root_cache() {
        return models_dir.join(filename);
    }
    let (owner, repo) = preset_owner_repo(preset);
    hub::hub_cache_dir(models_dir, owner, repo, preset.revision(), filename).join(filename)
}

fn run_preset(
    options: &FetchOptions,
    endpoint: &str,
    token: Option<&str>,
    preset: ModelPreset,
    filename: &str,
    models_dir: &Path,
) -> Result<PathBuf> {
    let dest = hosted_preset_cache_path(models_dir, preset, filename);
    let dest_dir = dest.parent().expect("preset cache parent");
    std::fs::create_dir_all(dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;

    if !options.force && use_cached_download(options, &dest, None)? {
        return Ok(dest);
    }

    let (owner, repo) = preset_owner_repo(preset);
    let url = hub::resolve_url(endpoint, owner, repo, preset.revision(), filename);
    let client = net::build_client()?;
    let bearer = net::bearer_for(&url, endpoint, token);
    options.downloading(&url);
    download_and_verify(options, &client, &url, &dest, bearer, None)?;

    Ok(dest)
}

/// Return a preset's Q6_K cache path without accessing the filesystem.
///
/// # Arguments
/// * `models_dir` - Root model cache directory.
/// * `preset` - Preset whose artifact path is needed.
///
/// # Returns
/// The hosted-artifact path or the local Q6_K path in the Hub cache directory
/// keyed by its hosted F16 source.
///
/// # Panics
/// Panics if a built-in preset repository is missing its owner component.
pub fn preset_q6_cache_path(models_dir: &Path, preset: ModelPreset) -> PathBuf {
    match preset.q6_artifact() {
        Q6Artifact::Hosted(filename) => hosted_preset_cache_path(models_dir, preset, filename),
        Q6Artifact::Quantize {
            f16_filename,
            q6_filename,
        } => {
            let (owner, repo) = preset_owner_repo(preset);
            hub::hub_cache_dir(models_dir, owner, repo, preset.revision(), f16_filename)
                .join(q6_filename)
        }
    }
}

/// Check offline whether a Q6_K preset needs a quantizer installed.
///
/// # Arguments
/// * `models_dir` - Root model cache directory.
/// * `preset` - Preset selected for Q6_K.
///
/// # Returns
/// Success when the GGUF is hosted, already cached, or a helper candidate exists.
///
/// # Errors
/// Returns installation instructions if an uncached preset needs local
/// quantization and a helper cannot be found beside Parakit or on PATH.
pub fn ensure_q6_quantizer(models_dir: &Path, preset: ModelPreset) -> Result<()> {
    match preset.q6_artifact() {
        Q6Artifact::Hosted(_) => {}
        Q6Artifact::Quantize { .. } => {
            if !preset_q6_cache_path(models_dir, preset).is_file() {
                find_quantizers()?;
            }
        }
    }
    Ok(())
}

fn run_preset_q6<G>(
    options: &FetchOptions,
    endpoint: &str,
    token: Option<&str>,
    preset: ModelPreset,
    models_dir: &Path,
    begin_quantization: impl FnOnce() -> Result<G>,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<PathBuf> {
    let f16_filename = match preset.q6_artifact() {
        Q6Artifact::Hosted(filename) => {
            return run_preset(options, endpoint, token, preset, filename, models_dir);
        }
        Q6Artifact::Quantize { f16_filename, .. } => f16_filename,
    };
    let q6 = preset_q6_cache_path(models_dir, preset);
    let dir = q6.parent().expect("preset cache parent");
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let _lock = acquire_artifact_lock(&q6)?;
    let f16 = dir.join(f16_filename);
    // A custom Hub fetch may own the published F16 path; keep preparation private.
    let temporary_f16 = artifact_sidecar_path(&f16, ".q6-source");
    if !options.force && q6.is_file() {
        clean_model_intermediate(&temporary_f16);
        return Ok(q6);
    }
    let quantizers = find_quantizers()?;
    let _ = writeln!(
        std::io::stderr(),
        "parakit: preparing {preset} Q6_K; a larger temporary download may be needed"
    );
    let source = if !options.force && use_cached_download(options, &f16, None)? {
        &f16
    } else {
        let (owner, repo) = preset_owner_repo(preset);
        let url = hub::resolve_url(endpoint, owner, repo, preset.revision(), f16_filename);
        let client = net::build_client()?;
        options.downloading(&url);
        download_and_verify(
            options,
            &client,
            &url,
            &temporary_f16,
            net::bearer_for(&url, endpoint, token),
            None,
        )?;
        &temporary_f16
    };
    let _quantization = begin_quantization()?;
    quantize_gguf(source, &q6, &quantizers, "q6_k", options, cancelled)?;
    clean_model_intermediate(&temporary_f16);
    Ok(q6)
}

fn clean_model_intermediate(path: &Path) {
    if let Err(error) = remove_if_exists(path) {
        let _ = writeln!(
            std::io::stderr(),
            "parakit: warning: model is ready, but temporary input cleanup failed: {error:#}"
        );
    }
}

fn run_official_nemo(
    options: &FetchOptions,
    endpoint: &str,
    token: Option<&str>,
    keep_nemo: bool,
    keep_f16: bool,
    models_dir: &Path,
) -> Result<PathBuf> {
    std::fs::create_dir_all(models_dir)
        .with_context(|| format!("create {}", models_dir.display()))?;
    let paths = FetchPaths {
        nemo: models_dir.join(NEMO_FILENAME),
        f16: models_dir.join(F16_FILENAME),
        q8: preset_cache_path(models_dir, OFFICIAL_NEMO_PRESET),
    };
    run_official_nemo_with_paths(options, endpoint, token, keep_nemo, keep_f16, paths)
}

fn run_official_nemo_with_paths(
    options: &FetchOptions,
    endpoint: &str,
    token: Option<&str>,
    keep_nemo: bool,
    keep_f16: bool,
    paths: FetchPaths,
) -> Result<PathBuf> {
    // Conversion and quantization use deterministic intermediate names. Hold
    // the same destination lock as the hosted download for the whole source
    // transaction so another fetch cannot remove, rename, or overwrite them.
    let _lock = acquire_artifact_lock(&paths.q8)?;
    if !options.force && paths.q8.is_file() {
        options.verbose_status(format_args!(
            "parakit: using cached model: {}",
            paths.q8.display()
        ));
        cleanup_intermediates(&paths, keep_nemo, keep_f16);
        return Ok(paths.q8);
    }

    let quantizers = find_quantizers()?;
    let nemo_url = net::rewrite_pinned_url(OFFICIAL_NEMO_URL, endpoint);
    let conversion_tools = if options.force || !paths.f16.is_file() {
        Some((
            tool_path("convert-parakeet-to-gguf.py")?,
            python_with_imports("import gguf, numpy, sentencepiece, torch")?,
        ))
    } else {
        None
    };

    if options.force {
        remove_if_exists(&paths.nemo)?;
        remove_if_exists(&paths.f16)?;
    }

    if let Some((converter, python)) = conversion_tools {
        ensure_nemo(&paths, options, &nemo_url, endpoint, token)?;
        convert_f16(
            "--nemo",
            &paths.nemo,
            &paths.f16,
            &python,
            &converter,
            options,
        )?;
    } else {
        options.status(format_args!(
            "parakit: using cached F16 GGUF: {}",
            paths.f16.display()
        ));
    }
    ensure_q8(&paths.f16, &paths.q8, &quantizers, options)?;

    cleanup_intermediates(&paths, keep_nemo, keep_f16);
    Ok(paths.q8)
}

fn run_url(
    options: &FetchOptions,
    url: &str,
    expected_sha: Option<&str>,
    models_dir: &Path,
) -> Result<PathBuf> {
    let file_name = url_file_name(url)?;
    let dest_dir = url_cache_dir(models_dir, url);
    std::fs::create_dir_all(&dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;
    let dest = dest_dir.join(&file_name);

    if !options.force && use_cached_download(options, &dest, expected_sha)? {
        return Ok(dest);
    }

    let client = net::build_client()?;
    options.downloading(url);
    // A user-supplied --url is never sent the Hub bearer token, even if it
    // happens to point at the resolved Hub endpoint host: the token is only
    // for requests parakit itself builds against the Hub.
    download_and_verify(options, &client, url, &dest, None, expected_sha)?;

    Ok(dest)
}

fn url_cache_dir(models_dir: &Path, url: &str) -> PathBuf {
    let key = crate::checksum::hex_digest(&Sha256::digest(url.as_bytes()));
    models_dir.join("url").join(key)
}

/// Use a cached model download when the destination exists and, when
/// the user supplied one, its SHA256 matches `expected_sha`.
///
/// Shared by hosted, direct-URL, and Hugging Face repo downloads.
///
/// # Arguments
///
/// * `options` - Shared fetch options; source of the verbose status line.
/// * `dest` - The destination path to check.
/// * `expected_sha` - Expected SHA256, if known.
///
/// # Returns
///
/// `true` when `dest` exists and, when `expected_sha` is supplied, matches it.
///
/// # Errors
///
/// Returns an error if the user supplied `expected_sha` and `dest` cannot be
/// hashed.
fn use_cached_download(
    options: &FetchOptions,
    dest: &Path,
    expected_sha: Option<&str>,
) -> Result<bool> {
    if !dest.is_file() {
        return Ok(false);
    }
    if let Some(expected) = expected_sha {
        if crate::checksum::sha256_file_hex(dest)? != expected {
            return Ok(false);
        }
    }
    options.verbose_status(format_args!(
        "parakit: using cached model: {}",
        dest.display()
    ));
    Ok(true)
}

fn url_file_name(url: &str) -> Result<String> {
    let without_extras = url.split(['?', '#']).next().unwrap_or(url);
    let name = without_extras.rsplit(['/', '\\']).next().unwrap_or("");
    validate_download_file_name(name)
        .with_context(|| format!("URL has no usable file name segment: {url}"))?;
    Ok(name.to_string())
}

fn validate_download_file_name(name: &str) -> Result<()> {
    if name.is_empty() || matches!(name, "." | "..") {
        bail!("file name segment is empty or relative");
    }
    if name.ends_with([' ', '.'])
        || name.chars().any(|c| {
            c <= '\u{1f}' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
    {
        bail!("file name '{name}' contains characters that are invalid on Windows");
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches(' ')
        .to_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            let mut chars = suffix.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some('1'..='9' | '¹' | '²' | '³'), None)
            )
        })
    });
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered_device {
        bail!("file name '{name}' is reserved on Windows");
    }
    Ok(())
}

fn toml_path_literal(path: &Path) -> String {
    toml::Value::String(path.to_string_lossy().into_owned()).to_string()
}

/// Download `url` to `dest` (via a `.gguf.part` staging file), verifying
/// against `expected_sha` when known.
///
/// # Errors
///
/// Returns an error if the download fails or does not match `expected_sha`.
fn download_and_verify(
    options: &FetchOptions,
    client: &Client,
    url: &str,
    dest: &Path,
    bearer: Option<&str>,
    expected_sha: Option<&str>,
) -> Result<()> {
    let _lock = acquire_artifact_lock(dest)?;
    if !options.force && use_cached_download(options, dest, expected_sha)? {
        return Ok(());
    }

    let partial = partial_path(dest);
    if options.force {
        remove_if_exists(&partial)?;
    }
    net::download_with_resume(client, url, &partial, bearer, expected_sha, options.quiet)?;
    if let Some(expected) = expected_sha {
        let sha = crate::checksum::sha256_file_hex(&partial)?;
        if sha != expected {
            remove_if_exists(&partial)?;
            bail!("downloaded file checksum mismatch for {url}: expected {expected}, got {sha}");
        }
    }

    move_into_place(&partial, dest)?;
    Ok(())
}

fn acquire_artifact_lock(dest: &Path) -> Result<File> {
    let lock_path = artifact_sidecar_path(dest, ".lock");
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open download lock {}", lock_path.display()))?;
    lock.lock_exclusive()
        .with_context(|| format!("lock download destination {}", dest.display()))?;
    Ok(lock)
}

fn partial_path(dest: &Path) -> PathBuf {
    artifact_sidecar_path(dest, ".part")
}

fn artifact_sidecar_path(dest: &Path, suffix: &str) -> PathBuf {
    let mut path = dest.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

#[derive(Debug)]
struct FetchPaths {
    nemo: PathBuf,
    f16: PathBuf,
    q8: PathBuf,
}

fn ensure_nemo(
    paths: &FetchPaths,
    options: &FetchOptions,
    nemo_url: &str,
    endpoint: &str,
    token: Option<&str>,
) -> Result<()> {
    if paths.nemo.is_file() {
        options.status(format_args!(
            "parakit: using cached checkpoint: {}",
            paths.nemo.display()
        ));
        return Ok(());
    }

    let client = net::build_client()?;
    let bearer = net::bearer_for(nemo_url, endpoint, token);
    options.downloading(nemo_url);
    download_and_verify(options, &client, nemo_url, &paths.nemo, bearer, None)?;
    Ok(())
}

fn convert_f16(
    input_flag: &str,
    checkpoint: &Path,
    f16: &Path,
    python: &Path,
    converter: &Path,
    options: &FetchOptions,
) -> Result<()> {
    let staging = f16.with_extension("gguf.converting");
    remove_if_exists(&staging)?;
    let mut command = Command::new(python);
    command
        .arg(converter)
        .arg(input_flag)
        .arg(checkpoint)
        .arg("--output")
        .arg(&staging);
    let result = options.run_command(&mut command, "converting checkpoint");
    publish_generated_model(&staging, f16, result)
}

fn ensure_q8(f16: &Path, q8: &Path, quantizers: &[PathBuf], options: &FetchOptions) -> Result<()> {
    quantize_gguf(f16, q8, quantizers, "q8_0", options, None)
}

fn quantize_gguf(
    f16: &Path,
    dest: &Path,
    quantizers: &[PathBuf],
    quant: &str,
    options: &FetchOptions,
    cancelled: Option<&dyn Fn() -> bool>,
) -> Result<()> {
    let staging = dest.with_extension("gguf.quantizing");
    remove_if_exists(&staging)?;
    // Separately installed conversion tools inherit their own loader environment.
    let mut commands = quantizers.iter().map(|executable| {
        let mut command = Command::new(executable);
        command
            .arg(f16)
            .arg(&staging)
            .arg(quant)
            .env("CRISPASR_QWEN3ASR_QUANT_AUDIO", "0");
        command
    });
    let mut primary = commands.next().expect("at least one quantizer candidate");
    let result = options.run_command_with_fallback(
        &mut primary,
        commands,
        &format!("preparing {} model", quant.to_ascii_uppercase()),
        cancelled,
    );
    publish_generated_model(&staging, dest, result)
}

fn publish_generated_model(staging: &Path, dest: &Path, result: Result<()>) -> Result<()> {
    let result = result.and_then(|()| move_into_place(staging, dest));
    if result.is_err() {
        let _ = remove_if_exists(staging);
    }
    result
}

fn python_with_imports(imports: &str) -> Result<PathBuf> {
    let python = ["python3", "python"]
        .into_iter()
        .find(|program| {
            Command::new(program)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
        .map(PathBuf::from)
        .context("Conversion requires Python 3. Install Python from https://www.python.org/downloads/ and then run: pip install -r scripts/requirements-convert.txt")?;
    let status = Command::new(&python)
        .arg("-c")
        .arg(imports)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .with_context(|| format!("run {}", python.display()))?;
    if status.success() {
        return Ok(python);
    }

    bail!("Conversion requires Python 3 to run `{imports}`. Install with: pip install -r scripts/requirements-convert.txt");
}

fn find_quantizers() -> Result<Vec<PathBuf>> {
    let name = exe_name("crispasr-quantize");
    let exe = env::current_exe().ok();
    let paths = env::var_os("PATH");
    let candidates = quantizer_candidates(&name, exe.as_deref(), paths.as_deref());
    if candidates.is_empty() {
        let install = if cfg!(windows) {
            "Run this from a Parakit checkout. For a custom app directory, add --install-dir DIR.\n  .\\scripts\\windows\\build.bat --quantizer-only"
        } else {
            "Add the quantizer to your Cargo install with this command.\n  cargo install --locked --git https://github.com/pszemraj/parakit.git parakit --no-default-features --features quantizer --bin crispasr-quantize"
        };
        bail!("{name} was not found as an executable beside Parakit or on PATH. {install}");
    }
    Ok(candidates)
}

fn quantizer_candidates(name: &str, exe: Option<&Path>, paths: Option<&OsStr>) -> Vec<PathBuf> {
    let beside_parakit = exe.map(|exe| exe.with_file_name(name));
    let from_path = paths
        .into_iter()
        .flat_map(env::split_paths)
        .map(|dir| dir.join(name));
    let mut candidates = Vec::new();
    for path in beside_parakit.into_iter().chain(from_path) {
        if !candidates.contains(&path) && quantizer_is_executable(&path) {
            candidates.push(path);
        }
    }
    candidates
}

fn quantizer_is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: path is a live NUL-terminated string and the remaining arguments are constants.
        let access =
            unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) };
        access == 0
    }
    #[cfg(not(unix))]
    true
}

fn tool_path(name: &str) -> Result<PathBuf> {
    let candidate = env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
    });
    candidate.with_context(|| {
        format!(
            "{name} was not found on PATH. Install the optional conversion tools described in docs/dev/README.md#source-rebuild. Hosted downloads do not need them."
        )
    })
}

fn run_command(command: &mut Command, label: &str) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("spawn command to {label}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(anyhow!("{label} failed with status {status}"))
    }
}

/// Move a completed download into place.
fn move_into_place(src: &Path, dst: &Path) -> Result<()> {
    std::fs::rename(src, dst).with_context(|| {
        format!(
            "move completed model from {} to {}",
            src.display(),
            dst.display()
        )
    })
}

fn cleanup_intermediates(paths: &FetchPaths, keep_nemo: bool, keep_f16: bool) {
    if !keep_nemo {
        clean_model_intermediate(&paths.nemo);
    }
    if !keep_f16 {
        clean_model_intermediate(&paths.f16);
    }
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("remove {}", path.display())),
    }
}

fn exe_name(name: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests;
