//! parakit - a push-to-talk dictation daemon.
//!
//! Architecture:
//!   - Main thread: parse CLI, set up subsystems, then run the hotkey backend.
//!     The hotkey loop is blocking and runs forever until SIGINT.
//!   - Recording coordinator thread: converts hotkey transitions into audio
//!     start/stop calls and owned PCM worker events.
//!   - Audio manager thread: owns the live cpal stream and follows the default
//!     input device.
//!   - cpal callback thread: mixes mic samples to mono and pushes them into a
//!     bounded SPSC ring for the audio drain thread.
//!   - Worker thread: receives Event messages via crossbeam-channel, runs
//!     transcription off the hotkey thread so input stays responsive.
//!
//! State machine (single-recording-at-a-time invariant):
//!   Idle --[Ctrl+Space down]--> Recording --[Ctrl+Space up]--> Transcribing --> Idle
//!
//! On Linux, `auto` uses global X11 Ctrl+Space or focused-field IBus PTT on
//! GNOME Wayland. The evdev/uinput proxy is explicit and experimental.

mod app;
mod cli;
mod config;
mod daemon;
#[cfg(target_os = "linux")]
mod ibus_command;
#[cfg(test)]
mod test_support;

use std::ffi::OsString;
use std::io::Write as _;
use std::sync::OnceLock;

/// Startup behavior selected by the internal restart marker.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchMode {
    Initial,
    Restart,
    RestartWithPreflight,
}

fn launch_environment() -> &'static [(OsString, OsString)] {
    static ENVIRONMENT: OnceLock<Vec<(OsString, OsString)>> = OnceLock::new();
    ENVIRONMENT.get_or_init(|| std::env::vars_os().collect())
}

fn main() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Debug::{
            GetErrorMode, SetErrorMode, SEM_FAILCRITICALERRORS, THREAD_ERROR_MODE,
        };
        // SAFETY: Preserve the inherited flags and set the process mode before
        // starting threads. Child tools inherit it, keeping loader errors in the CLI.
        unsafe { SetErrorMode(THREAD_ERROR_MODE(GetErrorMode()) | SEM_FAILCRITICALERRORS) };
    }

    let launch = match std::env::var_os(daemon::ipc::RESTART_ENV) {
        None => LaunchMode::Initial,
        Some(value) if value == daemon::ipc::RESTART_PREFLIGHT => LaunchMode::RestartWithPreflight,
        Some(_) => LaunchMode::Restart,
    };
    if launch != LaunchMode::Initial {
        // No threads have started yet. Keep the marker local to this launch.
        std::env::remove_var(daemon::ipc::RESTART_ENV);
    }
    // Capture the environment before applying native defaults or starting threads.
    let _ = launch_environment();
    unsafe { parakit::inference::initialize_crispasr_runtime_defaults() };
    if let Err(err) = app::run(launch) {
        // A reader that stops early, as in `parakit status | head -1`, ends the
        // command normally.
        if err.is::<parakit::output::StdoutClosed>() {
            return;
        }
        // A closed launching terminal must not turn exit status 1 into a panic.
        let _ = writeln!(std::io::stderr(), "parakit: error: {err:#}");
        std::process::exit(1);
    }
}
