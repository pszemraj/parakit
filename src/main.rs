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

use std::io::Write as _;

fn main() {
    // Apply environment defaults before starting threads or opening a model.
    unsafe { parakit::inference::initialize_crispasr_runtime_defaults() };
    let restarting = std::env::var_os(daemon::ipc::RESTART_ENV).is_some();
    if restarting {
        // No threads have started yet. Keep the marker local to this launch.
        std::env::remove_var(daemon::ipc::RESTART_ENV);
    }
    if let Err(err) = app::run(restarting) {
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
