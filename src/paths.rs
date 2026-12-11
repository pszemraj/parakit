//! Environment-driven path helpers shared by the config, cache, and daemon paths.

#[cfg(not(target_os = "windows"))]
use anyhow::Context;
use anyhow::Result;
use std::path::PathBuf;

/// Return the XDG-style cache base used by Unix-like parakit paths.
///
/// # Returns
///
/// `$XDG_CACHE_HOME` when set and non-empty, otherwise `$HOME/.cache`.
///
/// # Errors
///
/// Returns an error if no usable home directory is available.
#[cfg(not(target_os = "windows"))]
pub fn xdg_cache_base() -> Result<PathBuf> {
    xdg_base("XDG_CACHE_HOME", ".cache")
}

/// Resolve an XDG-style base directory: the named environment variable when
/// set and non-empty, otherwise `$HOME/<fallback_subdir>`.
///
/// Shared by [`xdg_cache_base`] and the config-path resolution in
/// `config.rs` (`config_path_with_override`, which calls
/// `xdg_base("XDG_CONFIG_HOME", ".config")`), which are otherwise identical
/// apart from the variable name and fallback subdirectory.
///
/// # Arguments
///
/// * `env_var` - XDG environment variable to check first (e.g.
///   `XDG_CACHE_HOME`).
/// * `fallback_subdir` - Subdirectory of `$HOME` to fall back to (e.g.
///   `.cache`).
///
/// # Returns
///
/// The resolved base directory.
///
/// # Errors
///
/// Returns an error if `env_var` does not supply the base and `HOME` is unset or empty.
#[cfg(not(target_os = "windows"))]
pub fn xdg_base(env_var: &str, fallback_subdir: &str) -> Result<PathBuf> {
    resolve_xdg_base(
        std::env::var_os(env_var),
        std::env::var_os("HOME"),
        fallback_subdir,
    )
}

/// Resolve an XDG-style base directory from already-read environment values.
///
/// Keeping the environment reads in [`xdg_base`] lets tests cover empty and missing values without mutating process-global environment state.
/// An empty value counts as unset for both variables, so an empty `HOME` never yields a path relative to the working directory.
///
/// # Arguments
///
/// * `xdg` - Value of the XDG environment variable, if set.
/// * `home` - Value of `HOME`, if set.
/// * `fallback_subdir` - Subdirectory of `home` to fall back to.
///
/// # Returns
///
/// `xdg` when nonempty, otherwise `home` joined with `fallback_subdir`.
///
/// # Errors
///
/// Returns an error if `xdg` is unset or empty and `home` is unset or empty.
#[cfg(not(target_os = "windows"))]
fn resolve_xdg_base(
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    fallback_subdir: &str,
) -> Result<PathBuf> {
    if let Some(path) = xdg.filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }

    let home = home
        .filter(|home| !home.is_empty())
        .context("HOME is unset or empty")?;
    Ok(PathBuf::from(home).join(fallback_subdir))
}

/// Resolve an optional explicit path override without reading the environment.
///
/// # Arguments
///
/// * `var_name` - Environment variable named in an empty-value error.
/// * `raw` - Already-read variable value; non-Unicode paths are preserved.
///
/// # Returns
///
/// The configured path, or `None` when the variable is unset.
///
/// # Errors
///
/// Returns an error when the variable is set to an empty value.
pub fn non_empty_env_path(
    var_name: &str,
    raw: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.is_empty() {
        anyhow::bail!("{var_name} is set but empty");
    }
    Ok(Some(PathBuf::from(raw)))
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn os(value: &str) -> Option<OsString> {
        Some(OsString::from(value))
    }

    #[test]
    fn nonempty_xdg_value_wins_over_home() {
        let base = resolve_xdg_base(os("/xdg/cache"), os("/home/user"), ".cache").unwrap();
        assert_eq!(base, PathBuf::from("/xdg/cache"));
    }

    #[test]
    fn unset_or_empty_xdg_value_falls_back_to_home() {
        for xdg in [None, os("")] {
            let base = resolve_xdg_base(xdg.clone(), os("/home/user"), ".cache").unwrap();
            assert_eq!(base, PathBuf::from("/home/user/.cache"), "{xdg:?}");
        }
    }

    #[test]
    fn unset_or_empty_home_is_an_error_not_a_relative_path() {
        for xdg in [None, os("")] {
            for home in [None, os("")] {
                let err = resolve_xdg_base(xdg.clone(), home.clone(), ".config")
                    .expect_err("no usable base must be an error");
                assert!(
                    err.to_string().contains("HOME is unset or empty"),
                    "xdg {xdg:?}, home {home:?}: {err:#}"
                );
            }
        }
    }
}
