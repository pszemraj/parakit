//! Platform model cache directory and model-file validation.

#[cfg(target_os = "windows")]
use anyhow::Context;
use anyhow::Result;
#[cfg(target_os = "windows")]
use directories::BaseDirs;
use std::path::{Path, PathBuf};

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

/// Resolve the selected model cache directory.
///
/// # Arguments
/// * `override_dir` - Explicit cache root, or `None` for the platform default.
///
/// # Returns
///
/// The directory where model artifacts are stored.
///
/// # Errors
///
/// Returns an error if the operating system does not expose a usable user
/// cache or local-data directory.
pub fn models_dir(override_dir: Option<&Path>) -> Result<PathBuf> {
    if let Some(dir) = override_dir {
        return Ok(dir.to_owned());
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
