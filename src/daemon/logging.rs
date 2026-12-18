//! Terminal-aware daemon logging.
//!
//! Output is best-effort: closing the launching terminal must not kill a daemon thread.

use anstyle::{AnsiColor, Style};
use chrono::{SecondsFormat, Utc};
use parakit::build_info;
use parakit::output::ProgressStage;
use std::fmt::Display;
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::daemon::{audio::MicInfo, hotkey, ipc::DaemonInfo};

/// Runtime logging level selected by CLI flags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LogLevel {
    /// Suppress stdout status output.
    Quiet,
    /// Print concise daemon status and transcripts.
    Normal,
    /// Print diagnostic paths, timings, and backend details.
    Verbose,
}

/// Shared logger used by daemon threads.
#[derive(Debug)]
pub(crate) struct Logger {
    level: LogLevel,
}

impl Logger {
    /// Build a logger for the requested level.
    ///
    /// # Returns
    ///
    /// A logger that writes stdout only when the level is not quiet.
    pub(crate) fn new(level: LogLevel) -> Self {
        Self { level }
    }

    /// Return whether verbose diagnostics are enabled.
    ///
    /// # Returns
    ///
    /// `true` when `--verbose` was passed.
    pub(crate) fn is_verbose(&self) -> bool {
        self.level == LogLevel::Verbose
    }

    /// Print a normal status line.
    pub(crate) fn line(&self, msg: &str) {
        if self.level != LogLevel::Quiet {
            let _ = writeln!(anstream::stdout(), "{msg}");
        }
    }

    /// Show activity during long work without interleaving verbose diagnostics.
    ///
    /// # Returns
    /// A guard that clears the indicator at the end of the operation.
    pub(crate) fn progress(&self, message: impl Into<String>) -> ProgressStage {
        let message = message.into();
        if self.is_verbose() {
            self.verbose(&message);
        }
        ProgressStage::new(message, self.level != LogLevel::Normal)
    }

    /// Print a verbose diagnostic line with an ISO timestamp.
    pub(crate) fn verbose(&self, msg: impl Display) {
        if self.is_verbose() {
            let _ = writeln!(
                anstream::stdout(),
                "{} {msg}",
                paint(timestamp(), AnsiColor::BrightBlack)
            );
        }
    }

    /// Print a warning line to stderr regardless of quiet mode.
    pub(crate) fn warn(&self, msg: impl Display) {
        let _ = writeln!(
            anstream::stderr(),
            "{} {msg}",
            paint("parakit: warning:", AnsiColor::Yellow)
        );
    }

    /// Print an error line to stderr regardless of quiet mode.
    pub(crate) fn error(&self, msg: &str) {
        let _ = writeln!(
            anstream::stderr(),
            "{} {msg}",
            paint("parakit: error:", AnsiColor::Red)
        );
    }

    /// Print a concise startup banner.
    pub(crate) fn banner(&self, info: BannerInfo<'_>) {
        if self.level == LogLevel::Quiet {
            return;
        }

        let mut out = anstream::stdout();
        let _ = writeln!(
            out,
            "{} {}",
            paint("parakit", AnsiColor::Cyan),
            build_info::PACKAGE_VERSION
        );
        let width = if self.is_verbose() { 8 } else { 6 };
        let mut field = |label: &str, value: &str| {
            let _ = writeln!(out, "  {label:<width$} {value}");
        };
        let daemon = info.daemon;
        field("model:", &daemon.model_name);
        field("dtype:", &daemon.dtype);
        field("mic:", &info.mic.name);
        if self.is_verbose() {
            for line in info.mic.detail_lines() {
                field("audio:", &line);
            }
            field("path:", &info.model_path.to_string_lossy());
            field("rules:", &daemon.cleaning_summary);
            field("sounds:", if daemon.sounds_on { "on" } else { "off" });
            field("logging:", daemon.log_summary.as_deref().unwrap_or("off"));
            field("insert:", &info.insertion);
            field("threads:", &daemon.threads.to_string());
            field("backend:", &daemon.backend);
            field("device:", &daemon.device);
            let _ = writeln!(out, "  build:");
            for line in build_info::diagnostic_lines() {
                let _ = writeln!(out, "    {line}");
            }
        }
    }

    /// Print the ready line and the stop instruction for this launch.
    pub(crate) fn ready(&self, restarted: bool) {
        let stop_hint = if restarted {
            "Run `parakit stop` to stop."
        } else {
            "Ctrl+C to stop."
        };
        self.line(&format!(
            "Ready: hold {} to dictate. {stop_hint}",
            hotkey::default_ptt_hint()
        ));
    }

    /// Print a microphone switch notice.
    pub(crate) fn mic_changed(&self, mic: &MicInfo) {
        self.line(&format!("parakit: mic changed: {}", mic.name));
        self.verbose(format!(
            "parakit: microphone configuration: {}",
            mic.summary()
        ));
    }

    /// Print a transcription-start line.
    ///
    /// # Arguments
    ///
    /// * `audio_secs` - Captured audio duration in seconds.
    /// * `wall_secs` - Wall-clock recording duration in seconds.
    pub(crate) fn transcribing(&self, audio_secs: f32, wall_secs: f32) {
        if self.is_verbose() {
            self.line(&format!(
                "parakit: transcribing ({audio_secs:.2}s audio, {wall_secs:.2}s wall)..."
            ));
        } else {
            self.line("parakit: transcribing...");
        }
    }

    /// Compare raw and cleaned text when they differ; timing requires verbose mode.
    ///
    /// # Arguments
    ///
    /// * `raw` - Transcript returned by the model.
    /// * `cleaned` - Transcript after optional cleanup rules.
    /// * `infer` - Time spent in model inference.
    pub(crate) fn transcript(&self, raw: &str, cleaned: &str, infer: Duration) {
        if self.level == LogLevel::Quiet {
            return;
        }

        let spacing = if raw == cleaned {
            " "
        } else {
            let _ = writeln!(
                anstream::stdout(),
                "{}    {}",
                paint("Raw:", AnsiColor::Yellow),
                paint(raw, AnsiColor::BrightYellow)
            );
            "  "
        };
        let timing = if self.is_verbose() {
            let infer_ms = infer.as_secs_f32() * 1000.0;
            format!(
                "  {}",
                paint(format!("({infer_ms:.0}ms)"), AnsiColor::BrightBlack)
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            anstream::stdout(),
            "{}{spacing}{}{timing}",
            paint("Clean:", AnsiColor::Green),
            paint(cleaned, AnsiColor::BrightGreen)
        );
    }
}

/// Startup fields rendered by [`Logger::banner`].
pub(crate) struct BannerInfo<'a> {
    /// Effective daemon metadata also exposed through IPC status.
    pub(crate) daemon: &'a DaemonInfo,
    /// Full model path for verbose output.
    pub(crate) model_path: &'a Path,
    /// Selected microphone.
    pub(crate) mic: &'a MicInfo,
    /// Text insertion state.
    pub(crate) insertion: String,
}

fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn paint(text: impl Display, color: AnsiColor) -> String {
    let style = Style::new().fg_color(Some(color.into()));
    format!("{}{}{}", style.render(), text, style.render_reset())
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
