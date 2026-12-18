//! `parakit cache` subcommands: dir and list.

use super::*;
use crate::cli::{CacheCli, CacheCommand};

/// Run a cache subcommand, defaulting to `list` when none is given.
///
/// # Arguments
/// * `cli` - Global cache path and output options.
/// * `cache` - Requested cache subcommand.
///
/// # Returns
/// Success after the requested cache operation.
///
/// # Errors
///
/// Returns an error when the cache path cannot be resolved, a directory
/// cannot be read or output cannot be written.
pub(super) fn run_cache_command(cli: &Cli, cache: &CacheCli) -> Result<()> {
    let dir = parakit::models::cache::models_dir(cli.models_dir.as_deref())?;
    match cache.command.as_ref().unwrap_or(&CacheCommand::List) {
        CacheCommand::Dir => {
            if !cli.quiet {
                outln!("{}", dir.display())?;
            }
        }
        CacheCommand::List => print_cache_list(&dir, cli.quiet)?,
    }
    Ok(())
}

fn print_cache_list(dir: &Path, quiet: bool) -> Result<()> {
    let mut top_level = list_gguf_files(dir)?;
    let mut custom = Vec::new();
    for source in ["hub", "url"] {
        let source_dir = dir.join(source);
        if cache_metadata(&source_dir)?.is_none() {
            continue;
        }
        for subdir in cache_entries(&source_dir)? {
            if cache_metadata(&subdir)?.is_some_and(|metadata| metadata.is_dir()) {
                custom.extend(list_gguf_files(&subdir)?);
            }
        }
    }
    if quiet {
        return Ok(());
    }
    outln!("parakit cache")?;
    outln!("  dir: {}", dir.display())?;
    if top_level.is_empty() && custom.is_empty() {
        outln!("  models: none")?;
        return Ok(());
    }

    outln!("  models:")?;
    let default = fetch::preset_cache_path(dir, ModelPreset::default());
    top_level.sort();
    custom.sort();
    for path in top_level.iter().chain(&custom) {
        print_cache_entry(path, &relative_cache_display(dir, path), path == &default)?;
    }
    Ok(())
}

/// Missing cache directories are normal until the first download.
fn cache_entries(dir: &Path) -> Result<Vec<PathBuf>> {
    let context = || format!("could not read model cache {}", dir.display());
    let entries = match std::fs::read_dir(dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result.with_context(context)?,
    };
    entries
        .map(|entry| Ok(entry.with_context(context)?.path()))
        .collect()
}

/// Follow cache symlinks and ignore entries that have no target.
fn cache_metadata(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match path.metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(err) => Err(err)
            .with_context(|| format!("could not inspect model cache entry {}", path.display())),
    }
}

/// List `.gguf` files directly inside `dir`.
fn list_gguf_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in cache_entries(dir)? {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
            && cache_metadata(&path)?.is_some_and(|metadata| metadata.is_file())
        {
            files.push(path);
        }
    }
    Ok(files)
}

/// Join a relative path's components with `/`, regardless of platform.
///
/// Builds `parakit cache list` display paths. The caller applies its own policy for a path that turns out not to be relative to the expected base.
///
/// # Arguments
///
/// * `rel` - A relative path, already stripped of its base directory.
///
/// # Returns
///
/// `rel`'s components joined with `/`.
fn slash_joined(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Display a cache entry by its path relative to `dir`,
/// with `/` separators regardless of platform.
fn relative_cache_display(dir: &Path, path: &Path) -> String {
    path.strip_prefix(dir)
        .map(slash_joined)
        .unwrap_or_else(|_| model_file_name(path))
}

fn print_cache_entry(path: &Path, display_name: &str, is_default_q8: bool) -> Result<()> {
    let dtype = gguf::dtype_label(path);
    let size = path
        .metadata()
        .map(|meta| format_file_size(meta.len()))
        .unwrap_or_else(|_| "unknown size".to_string());
    let default_marker = if is_default_q8 { " default" } else { "" };
    outln!("    {display_name}{default_marker}: {dtype}, {size}")
}
