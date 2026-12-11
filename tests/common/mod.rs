//! Shared integration-test filesystem fixtures.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Build a command for the Cargo-built `parakit` binary with isolated runtime and cache dirs.
///
/// # Arguments
///
/// * `root` - Fixture root that receives `runtime` and `cache` directories.
///
/// # Returns
///
/// A command with `XDG_RUNTIME_DIR` and `XDG_CACHE_HOME` rooted below `root`.
#[allow(dead_code)]
pub(crate) fn isolated_parakit(root: &Path) -> Command {
    isolated_parakit_from(root, Path::new(env!("CARGO_BIN_EXE_parakit")))
}

/// Build a command for a specific `parakit` executable with isolated runtime and cache dirs.
///
/// # Arguments
///
/// * `root` - Fixture root that receives `runtime` and `cache` directories.
/// * `exe` - Executable to run.
///
/// # Returns
///
/// A command with `XDG_RUNTIME_DIR` and `XDG_CACHE_HOME` rooted below `root`.
#[allow(dead_code)]
pub(crate) fn isolated_parakit_from(root: &Path, exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env("XDG_CACHE_HOME", root.join("cache"));
    command
}

/// Return a clean test fixture root under `target/tmp`.
///
/// # Arguments
///
/// * `namespace` - Directory grouping for a related fixture suite.
/// * `name` - Specific fixture case name.
///
/// # Returns
///
/// A process-scoped fixture directory path. Any previous contents at that path
/// are removed.
///
/// # Panics
///
/// Does not panic.
pub(crate) fn fixture_root(namespace: &str, name: &str) -> PathBuf {
    let root = Path::new("target")
        .join("tmp")
        .join(namespace)
        .join(format!("{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    root
}

/// Return a clean fixture root and create empty files relative to it.
///
/// # Arguments
///
/// * `namespace` - Directory grouping for a related fixture suite.
/// * `name` - Specific fixture case name.
/// * `files` - Relative file paths to create below the fixture root.
///
/// # Returns
///
/// The clean fixture root containing the requested files.
///
/// # Panics
///
/// Panics if any fixture file cannot be created.
pub(crate) fn fixture_root_with_files(namespace: &str, name: &str, files: &[&str]) -> PathBuf {
    let root = fixture_root(namespace, name);
    for file in files {
        touch(&root.join(file));
    }
    root
}

/// Create an empty fixture file, including parent directories.
///
/// # Arguments
///
/// * `path` - File path to create.
///
/// # Panics
///
/// Panics if the parent directory or fixture file cannot be created.
pub(crate) fn touch(path: &Path) {
    fs::create_dir_all(path.parent().expect("fixture file should have parent"))
        .expect("fixture parent should be created");
    fs::write(path, b"").expect("fixture file should be created");
}

/// Copy the executable away from adjacent helpers and omit helper directories from PATH.
///
/// # Arguments
///
/// * `root` - Subprocess fixture root and working directory.
/// * `exe` - Original executable built by Cargo.
///
/// # Returns
///
/// The copied executable path and the filtered child PATH.
///
/// # Panics
///
/// Panics if the test executable or its adjacent Windows DLLs cannot be copied,
/// or if the child PATH cannot be assembled.
#[allow(dead_code)]
pub(crate) fn copy_without_quantizer(root: &Path, exe: &Path) -> (PathBuf, OsString) {
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let copy = bin.join(exe.file_name().unwrap());
    // Link rather than copy where possible: writing the file leaves a window in which a child
    // forked by a concurrent test still holds the write descriptor, and executing the copy then
    // fails with "Text file busy".
    if fs::hard_link(exe, &copy).is_err() {
        fs::copy(exe, &copy).unwrap();
    }
    // Moving a Windows executable also moves its first DLL search directory.
    #[cfg(windows)]
    for entry in fs::read_dir(exe.parent().unwrap()).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            fs::copy(path, bin.join(entry.file_name())).unwrap();
        }
    }

    let quantizer = format!("crispasr-quantize{}", env::consts::EXE_SUFFIX);
    let inherited_path = env::var_os("PATH").unwrap_or_default();
    let path = env::join_paths(
        env::split_paths(&inherited_path).filter(|dir| !root.join(dir).join(&quantizer).is_file()),
    )
    .unwrap();
    (copy, path)
}
