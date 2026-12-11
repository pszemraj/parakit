//! Platform model cache directory and model-file validation.

#[cfg(target_os = "windows")]
use anyhow::Context;
use anyhow::Result;
#[cfg(target_os = "windows")]
use directories::BaseDirs;
use std::path::{Path, PathBuf};

/// Environment variable that overrides the platform model cache directory.
pub const MODELS_DIR_ENV: &str = "PARAKIT_MODELS_DIR";

/// Verify that a model path names a regular file.
///
/// This check is shared by `parakit start`, which must reject an explicit bad
/// path before initializing desktop/audio resources, the `transcribe-file`
/// example, and [`crate::inference`], which must defend direct engine callers
/// too.
///
/// # Returns
///
/// `Ok(())` when `path` is a regular file.
///
/// # Errors
///
/// Returns an error when `path` is not a regular file.
pub fn validate_model_file(path: &Path) -> Result<()> {
    if !path.is_file() {
        anyhow::bail!("model path is not a file: {}", path.display());
    }
    Ok(())
}

/// Return the platform cache directory that holds parakit model files.
///
/// # Returns
///
/// The directory where model artifacts are stored.
///
/// # Errors
///
/// Returns an error if the operating system does not expose a usable user
/// cache or local-data directory.
pub fn models_dir() -> Result<PathBuf> {
    if let Some(path) =
        crate::paths::non_empty_env_path(MODELS_DIR_ENV, std::env::var_os(MODELS_DIR_ENV))?
    {
        return Ok(path);
    }

    #[cfg(target_os = "windows")]
    {
        let dirs = BaseDirs::new().context("could not determine user cache directory")?;
        Ok(dirs
            .data_local_dir()
            .join("parakit")
            .join("Cache")
            .join("models"))
    }

    #[cfg(not(target_os = "windows"))]
    {
        Ok(crate::paths::xdg_cache_base()?
            .join("parakit")
            .join("models"))
    }
}
