//! Per-user daemon lock and runtime paths.

use anyhow::{Context, Result};
use fs2::FileExt;
use std::fs::{create_dir_all, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SINGLETON_START_WAIT: Duration = Duration::from_millis(100);
// The replacement may start before the old daemon finishes worker shutdown.
const SINGLETON_RESTART_WAIT: Duration = Duration::from_secs(10);
const SINGLETON_RETRY_INTERVAL: Duration = Duration::from_millis(5);

/// Acquire the per-user daemon lock.
///
/// # Returns
///
/// An owned lock handle. Keep it alive for the daemon lifetime.
///
/// # Errors
///
/// Returns an error if the runtime directory cannot be created, the lock file
/// cannot be opened, or another process already holds the lock.
pub(crate) fn acquire_singleton_lock(restarting: bool) -> Result<DaemonLock> {
    let path = singleton_lock_path()?;
    let wait = if restarting {
        SINGLETON_RESTART_WAIT
    } else {
        SINGLETON_START_WAIT
    };
    acquire_singleton_lock_at(&path, wait)
}

/// Check an existing daemon lock without creating runtime state.
///
/// Shared probes do not contend with one another, but they fail while the
/// daemon owns its exclusive lock.
///
/// # Returns
///
/// `true` when an existing lock file is exclusively held, otherwise `false`.
///
/// # Errors
///
/// Returns an error when an existing lock file cannot be opened or queried.
pub(crate) fn singleton_lock_held() -> Result<bool> {
    singleton_lock_held_at(&singleton_lock_path()?)
}

/// Marker returned when another process already owns the daemon lock.
#[derive(Debug)]
pub(crate) struct DaemonAlreadyRunning;

impl std::fmt::Display for DaemonAlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("daemon is already running")
    }
}

impl std::error::Error for DaemonAlreadyRunning {}

/// Per-user daemon singleton lock.
pub(crate) struct DaemonLock {
    file: File,
}

impl Drop for DaemonLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

fn singleton_lock_path() -> Result<PathBuf> {
    Ok(daemon_runtime_dir()?.join("parakit.lock"))
}

/// Return the per-user daemon control socket path.
///
/// # Returns
///
/// A Unix-domain socket path under the daemon runtime directory.
///
/// # Errors
///
/// Returns an error when the runtime directory cannot be determined.
#[cfg(unix)]
pub(crate) fn control_socket_path() -> Result<PathBuf> {
    Ok(daemon_runtime_dir()?.join("control.sock"))
}

/// Return the per-user daemon runtime directory.
///
/// # Returns
///
/// A platform-appropriate directory for daemon lock files.
///
/// # Errors
///
/// Returns an error when the user's base directories cannot be determined.
fn daemon_runtime_dir() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        if !runtime_dir.as_os_str().is_empty() {
            return Ok(PathBuf::from(runtime_dir).join("parakit"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let dirs =
            directories::BaseDirs::new().context("could not determine user runtime directory")?;
        Ok(dirs.data_local_dir().join("parakit").join("run"))
    }

    #[cfg(not(target_os = "windows"))]
    {
        Ok(parakit::paths::xdg_cache_base()?
            .join("parakit")
            .join("run"))
    }
}

fn acquire_singleton_lock_at(path: &Path, wait: Duration) -> Result<DaemonLock> {
    if let Some(parent) = path.parent() {
        create_dir_all(parent)
            .with_context(|| format!("create daemon lock dir {}", parent.display()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("open daemon lock {}", path.display()))?;

    // Status/doctor briefly hold shared probe locks. Allow those probes to
    // finish before concluding that another daemon owns the singleton.
    let deadline = Instant::now() + wait;
    for () in super::poll_ticks(deadline, SINGLETON_RETRY_INTERVAL) {
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(DaemonLock { file }),
            Err(err) if is_daemon_lock_contention(&err) => {}
            Err(err) => {
                return Err(err).with_context(|| format!("lock daemon lock {}", path.display()));
            }
        }
    }
    Err(DaemonAlreadyRunning.into())
}

fn singleton_lock_held_at(path: &Path) -> Result<bool> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("open daemon lock {}", path.display()));
        }
    };

    match FileExt::try_lock_shared(&file) {
        Ok(()) => {
            FileExt::unlock(&file)
                .with_context(|| format!("unlock daemon lock probe {}", path.display()))?;
            Ok(false)
        }
        Err(error) if is_daemon_lock_contention(&error) => Ok(true),
        Err(error) => Err(error).with_context(|| format!("probe daemon lock {}", path.display())),
    }
}

fn is_daemon_lock_contention(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::WouldBlock {
        return true;
    }

    #[cfg(target_os = "windows")]
    {
        // LockFileEx reports ERROR_LOCK_VIOLATION rather than mapping the
        // condition to ErrorKind::WouldBlock.
        err.raw_os_error() == Some(33)
    }

    #[cfg(not(target_os = "windows"))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_lock_blocks_second_holder() {
        let path = crate::test_support::fixture_root("parakit-lock-test", "singleton")
            .join("parakit.lock");

        let first =
            acquire_singleton_lock_at(&path, Duration::ZERO).expect("first lock should succeed");
        assert!(singleton_lock_held_at(&path).expect("held lock should be observable"));
        let Err(second) = acquire_singleton_lock_at(&path, SINGLETON_START_WAIT) else {
            panic!("a held daemon lock should reject another owner");
        };
        assert!(second.is::<DaemonAlreadyRunning>(), "{second:#}");
        assert_eq!(second.to_string(), "daemon is already running");
        drop(first);
        assert!(!singleton_lock_held_at(&path).expect("released lock should be observable"));
        let third = acquire_singleton_lock_at(&path, SINGLETON_START_WAIT)
            .expect("lock should release after drop");
        drop(third);
    }

    #[test]
    fn singleton_lock_probe_does_not_create_missing_state() {
        let path = crate::test_support::fixture_root("parakit-lock-test", "missing-probe")
            .join("missing")
            .join("parakit.lock");
        assert!(!path.exists());
        assert!(!singleton_lock_held_at(&path).expect("missing lock should be free"));
        assert!(!path.exists());
    }

    #[test]
    fn singleton_start_waits_for_a_transient_shared_probe() {
        let path = crate::test_support::fixture_root("parakit-lock-test", "shared-probe")
            .join("parakit.lock");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let probe = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        FileExt::lock_shared(&probe).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(probe);
        });

        let daemon = acquire_singleton_lock_at(&path, Duration::from_secs(5))
            .expect("startup should wait for the short shared probe");
        release.join().unwrap();
        assert!(singleton_lock_held_at(&path).unwrap());
        drop(daemon);
        assert!(!singleton_lock_held_at(&path).unwrap());
    }
}
