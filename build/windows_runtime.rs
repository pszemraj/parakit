//! File discovery and cleanup shared by Windows runtime bundles.

use std::fs;
use std::io;
use std::path::Path;

fn dll_name(entry: fs::DirEntry) -> Option<String> {
    let path = entry.path();
    if path.extension()?.eq_ignore_ascii_case("dll") && path.is_file() {
        entry.file_name().into_string().ok()
    } else {
        None
    }
}

/// List matching DLL files in filename order, ignoring unreadable entries.
///
/// # Arguments
///
/// * `dir` - Toolkit, library, or staging directory to inspect.
/// * `matches` - Predicate applied to each DLL filename.
///
/// # Returns
///
/// Matching filenames, or an empty list if the directory cannot be read.
pub(crate) fn dll_names(dir: &Path, matches: fn(&str) -> bool) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter_map(dll_name)
        .filter(|name| matches(name))
        .collect();
    names.sort();
    names
}

/// Remove matching runtime DLLs from an existing staging directory.
///
/// # Arguments
///
/// * `dir` - Bundle directory created by the build script.
/// * `matches` - Predicate identifying stale runtime DLL filenames.
///
/// # Returns
///
/// `Ok(())` after removing all matching files.
///
/// # Errors
///
/// Propagates directory, entry and removal errors so stale files cannot ship.
pub(crate) fn remove_runtime_dlls(dir: &Path, matches: fn(&str) -> bool) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        if let Some(name) = dll_name(entry?).filter(|name| matches(name)) {
            fs::remove_file(dir.join(name))?;
        }
    }
    Ok(())
}
