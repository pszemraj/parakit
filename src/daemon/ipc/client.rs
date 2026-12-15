//! Client side of the control protocol: helper-command dispatch, daemon-absent handling, and output.

use super::*;
use parakit::outln;
use parakit::output::ProgressStage;
use std::io::IsTerminal;

/// Check whether the daemon control endpoint answers a status request.
///
/// # Returns
///
/// `true` only when a live endpoint returns a status response.
///
/// # Errors
///
/// Returns transport errors other than an absent endpoint.
#[cfg(any(unix, target_os = "windows"))]
pub(crate) fn daemon_responsive() -> Result<bool> {
    match send_command(&IpcCommand::Status) {
        Ok(IpcResponse::Status { .. }) => Ok(true),
        Ok(_) => Ok(false),
        Err(error) if error.is::<DaemonNotRunning>() => Ok(false),
        Err(error) => Err(error),
    }
}

/// Run one IPC client command and print a concise response.
///
/// # Arguments
///
/// * `command` - Command to send to the running daemon.
/// * `quiet` - Suppress stdout on success.
/// * `verbose` - Print an extended detail block for `Status` responses. Has
///   no effect on other commands, so their output is unaffected either way.
///
/// # Returns
///
/// `Ok(())` when the command completed successfully.
///
/// # Errors
///
/// Returns an error when a command that needs live daemon state is used while
/// no daemon is listening, or when the daemon reports failure. An absent
/// daemon is a successful state for `Status` and `Stop`.
pub(crate) fn run_client(command: IpcCommand, quiet: bool, verbose: bool) -> Result<()> {
    let stop_deadline =
        Instant::now() + STOP_INSERTION_WAIT + STOP_RESPONSE_GRACE + IPC_TRANSPORT_TIMEOUT;
    let response = match send_command(&command) {
        Ok(response) => response,
        Err(err) if err.is::<DaemonNotRunning>() => {
            return handle_daemon_not_running(&command, quiet, stop_deadline);
        }
        Err(err) => return Err(err),
    };
    match response {
        IpcResponse::Ok { message } => {
            if matches!(&command, IpcCommand::Stop) {
                let _progress = stopping_progress(quiet);
                wait_for_daemon_stop(stop_deadline, false)?;
            }
            if !quiet {
                outln!("{}", completed_command_message(&command, &message))?;
            }
            Ok(())
        }
        IpcResponse::Status {
            phase,
            last_transcript_len,
            parakit_version,
            cleaner_version,
            detail,
        } => {
            if !quiet {
                // Keep phase and transcript summary first for scripts reading those lines.
                outln!("parakit: {phase}")?;
                outln!(
                    "last transcript: {}",
                    last_transcript_summary(last_transcript_len, detail.as_deref())
                )?;
                print_status_versions(parakit_version.as_deref(), cleaner_version)?;
                if verbose {
                    print_status_detail(detail.as_deref())?;
                }
            }
            Ok(())
        }
        IpcResponse::History { entries } => {
            if !quiet {
                print_history(&entries)?;
            }
            Ok(())
        }
        IpcResponse::HistoryText { text } => {
            if !quiet {
                outln!("{text}")?;
            }
            Ok(())
        }
        IpcResponse::Err { message }
            if matches!(command, IpcCommand::Restart)
                && message.starts_with("invalid control command") =>
        {
            bail!("this daemon predates `parakit restart`. Run `parakit stop`, then start it again with your usual arguments")
        }
        IpcResponse::Err { message } => bail!("{message}"),
    }
}

/// Print the CLI and responding daemon versions, with upgrade guidance when needed.
///
/// # Arguments
/// * `daemon_version` - Package version supplied by the daemon, if supported.
/// * `daemon_cleaner` - Cleaner revision supplied by the daemon, if supported.
///
/// # Errors
/// Returns an error when stdout cannot be written.
fn print_status_versions(daemon_version: Option<&str>, daemon_cleaner: Option<u32>) -> Result<()> {
    let cli_version = parakit::build_info::PACKAGE_VERSION;
    let cli_cleaner = parakit::rules::CLEANER_VERSION;
    outln!("CLI version: {cli_version} (cleaner {cli_cleaner})")?;
    match daemon_version {
        Some(version) => {
            let cleaner =
                daemon_cleaner.map_or_else(|| "unreported".to_owned(), |value| value.to_string());
            outln!("daemon version: {version} (cleaner {cleaner})")?;
            if version != cli_version || daemon_cleaner.is_some_and(|value| value != cli_cleaner) {
                outln!("parakit: CLI and daemon versions differ. If Cargo replaced the binary at its original path and the daemon is 0.5.6 or newer, use `parakit restart`. Otherwise use `parakit stop` and start the new binary with your usual options. For Windows bundles, run `parakit stop` before installing.")?;
            }
        }
        None => outln!("daemon version: unreported. For upgrades, run `parakit stop` before installing, then start the new binary with your usual options.")?,
    }
    Ok(())
}

/// List remembered transcripts, print one in full, or browse them in a terminal.
///
/// # Arguments
///
/// * `limit` - Maximum listing or picker entries.
/// * `plain` - Print the listing even in a terminal.
/// * `text` - Print this transcript's full text, using a 1-based index.
/// * `quiet` - Suppress output and interactive selection.
///
/// # Returns
///
/// Success after printing, browsing, or cancellation.
///
/// # Errors
///
/// Returns daemon, lookup, clipboard, or terminal errors. Quiet and nonterminal
/// invocations never enter raw terminal mode.
pub(crate) fn run_history(
    limit: Option<usize>,
    plain: bool,
    text: Option<usize>,
    quiet: bool,
) -> Result<()> {
    if !history_picker_enabled(
        plain,
        text,
        quiet,
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    ) && text.is_none()
    {
        return run_client(IpcCommand::History { limit }, quiet, false);
    }
    let command = IpcCommand::History { limit };
    let response = match send_command(&command) {
        Ok(response) => response,
        Err(error) if error.is::<DaemonNotRunning>() => {
            return handle_daemon_not_running(&command, quiet, Instant::now());
        }
        Err(error) => return Err(error),
    };
    let entries = match response {
        IpcResponse::History { entries } => entries,
        IpcResponse::Err { message } => bail!(message),
        _ => bail!("unexpected history response"),
    };
    if let Some(index) = text {
        let entry = entries.get(index - 1).with_context(|| {
            format!(
                "only {} transcripts remembered in this daemon session",
                entries.len()
            )
        })?;
        return run_client(
            IpcCommand::HistoryText {
                reference: entry.reference.clone(),
            },
            quiet,
            false,
        );
    }
    if entries.is_empty() {
        return print_history(&entries);
    }
    super::history_picker::run(entries)
}

/// Restrict raw-mode interaction to ordinary foreground terminal invocations.
fn history_picker_enabled(
    plain: bool,
    text: Option<usize>,
    quiet: bool,
    stdin_terminal: bool,
    stdout_terminal: bool,
) -> bool {
    !plain && text.is_none() && !quiet && stdin_terminal && stdout_terminal
}

fn stopping_progress(quiet: bool) -> Option<ProgressStage> {
    (!quiet && std::io::stdout().is_terminal())
        .then(|| ProgressStage::new("parakit: stopping...", false))
}

#[cfg(any(unix, target_os = "windows"))]
fn completed_command_message<'a>(command: &IpcCommand, server_message: &'a str) -> &'a str {
    if matches!(command, IpcCommand::Stop) {
        "stopped"
    } else {
        server_message
    }
}

#[cfg(any(unix, target_os = "windows"))]
fn wait_for_daemon_stop(mut deadline: Instant, stop_pending: bool) -> Result<()> {
    if stop_pending {
        // An absent endpoint can mean startup, not just teardown. Deliver the
        // pending stop within a bounded discovery window, then allow the
        // daemon its full existing worker/insertion shutdown budget.
        while instance::singleton_lock_held()? && Instant::now() < deadline {
            match send_command(&IpcCommand::Stop) {
                Ok(IpcResponse::Ok { .. }) => {
                    deadline = Instant::now()
                        + STOP_INSERTION_WAIT
                        + STOP_RESPONSE_GRACE
                        + IPC_TRANSPORT_TIMEOUT;
                    break;
                }
                Ok(IpcResponse::Err { message }) => bail!("{message}"),
                Ok(_) => bail!("unexpected daemon stop response"),
                Err(error) if error.is::<DaemonNotRunning>() => {}
                Err(error) => return Err(error),
            }
            thread::sleep(STOP_LOCK_POLL);
        }
    }
    wait_for_daemon_stop_with_probe(deadline, instance::singleton_lock_held)
}

#[cfg(any(unix, target_os = "windows"))]
fn wait_for_daemon_stop_with_probe(
    deadline: Instant,
    mut lock_held: impl FnMut() -> Result<bool>,
) -> Result<()> {
    for () in crate::daemon::poll_ticks(deadline, STOP_LOCK_POLL) {
        if !lock_held().context("check daemon shutdown")? {
            return Ok(());
        }
    }
    #[cfg(not(target_os = "windows"))]
    bail!("daemon stop timed out; if this persists, identify the daemon with `pgrep -af parakit` and end that process");
    #[cfg(target_os = "windows")]
    bail!("daemon stop timed out; if this persists, identify the daemon with `Get-Process parakit` and end it with `Stop-Process -Id <PID>`");
}

#[cfg(any(unix, target_os = "windows"))]
#[derive(Debug, Eq, PartialEq)]
enum DaemonNotRunningDisposition {
    Success(&'static str),
    WaitForStop,
    Error(&'static str),
}

/// Return the user-facing result for a command when no daemon endpoint exists.
///
/// Status queries and stop requests are idempotent state checks once the
/// singleton lock is free. A held lock means the daemon may still be starting
/// or stopping, so reporting a settled "not running" state would be misleading.
#[cfg(any(unix, target_os = "windows"))]
fn daemon_not_running_disposition(
    command: &IpcCommand,
    singleton_held: bool,
) -> DaemonNotRunningDisposition {
    match command {
        IpcCommand::Stop if singleton_held => DaemonNotRunningDisposition::WaitForStop,
        IpcCommand::Status if singleton_held => {
            DaemonNotRunningDisposition::Error(
                "daemon control endpoint is unavailable while the singleton lock is held; it may still be starting or stopping",
            )
        }
        IpcCommand::Status => DaemonNotRunningDisposition::Success("parakit: not running"),
        IpcCommand::Stop => {
            DaemonNotRunningDisposition::Success("parakit: not running; nothing to stop")
        }
        IpcCommand::Restart
        | IpcCommand::CopyLast { .. }
        | IpcCommand::History { .. }
        | IpcCommand::TestPaste { .. }
        | IpcCommand::HistoryText { .. }
        | IpcCommand::CopyHistory { .. } => {
            DaemonNotRunningDisposition::Error(
                "daemon is not running; start it with `parakit start` first",
            )
        }
    }
}

#[cfg(any(unix, target_os = "windows"))]
fn handle_daemon_not_running(command: &IpcCommand, quiet: bool, deadline: Instant) -> Result<()> {
    let singleton_held = if matches!(command, IpcCommand::Status | IpcCommand::Stop) {
        instance::singleton_lock_held().context("probe existing daemon singleton lock")?
    } else {
        false
    };
    match daemon_not_running_disposition(command, singleton_held) {
        DaemonNotRunningDisposition::WaitForStop => {
            {
                let _progress = stopping_progress(quiet);
                wait_for_daemon_stop(deadline, true)?;
            }
            if !quiet {
                outln!("stopped")?;
            }
            Ok(())
        }
        DaemonNotRunningDisposition::Success(message) => {
            if !quiet {
                outln!("{message}")?;
            }
            Ok(())
        }
        DaemonNotRunningDisposition::Error(message) => bail!("{message}"),
    }
}

/// Print the `History` command's transcript listing.
///
/// # Arguments
///
/// * `entries` - Transcripts remembered by the daemon, newest first.
///
/// # Errors
///
/// Returns an error when stdout cannot be written.
fn print_history(entries: &[HistoryEntry]) -> Result<()> {
    if entries.is_empty() {
        return outln!("no transcripts remembered in this daemon session");
    }
    for entry in entries {
        outln!(
            "{index:<3}{age:<10}{chars:>4} chars  {preview}",
            index = entry.index,
            age = format_age(entry.age_secs),
            chars = entry.chars,
            preview = entry.preview,
        )?;
    }
    Ok(())
}

/// Print the `status --verbose` detail block.
///
/// # Arguments
///
/// * `detail` - Extended runtime detail from the daemon's `Status` response,
///   or `None` when the daemon has not yet called `set_info` (e.g. still
///   starting up).
///
/// # Errors
///
/// Returns an error when stdout cannot be written.
fn print_status_detail(detail: Option<&StatusDetail>) -> Result<()> {
    let Some(detail) = detail else {
        return outln!("  detail unavailable (daemon starting)");
    };
    outln!("  pid:        {}", detail.pid)?;
    outln!("  uptime:     {}", format_uptime(detail.uptime_secs))?;
    outln!("  dictations: {}", detail.dictation_count)?;
    outln!("  mic:        {}", detail.mic)?;
    outln!("  model:      {} ({})", detail.model, detail.dtype)?;
    if let Some(preset) = &detail.model_preset {
        outln!("  preset:     {preset}")?;
    }
    if let (Some(language), Some(budget)) = (
        &detail.controls.qwen_language,
        detail.controls.qwen_max_new_tokens,
    ) {
        outln!("  Qwen:       language={language}, max_new_tokens={budget}")?;
    }
    if let (Some(language), Some(mode)) = (
        &detail.controls.cohere_language,
        &detail.controls.cohere_transcript_mode,
    ) {
        outln!("  Cohere:     language={language}, transcript_mode={mode}")?;
    }
    if let Some(model) = &detail.model_status {
        outln!("  residency:  {}", model.residency.label())?;
        if model.idle_minutes == 0 {
            outln!("  model idle: disabled")?;
        } else {
            outln!("  model idle: {} minutes", model.idle_minutes)?;
        }
        if let Some(error) = &model.last_error {
            outln!("  model error: {error}")?;
        }
    }
    outln!(
        "  device:     {} ({}, {} threads)",
        detail.device,
        detail.backend,
        detail.threads
    )?;
    outln!("  paste mode: {}", detail.paste_mode)?;
    if let Some(backend) = &detail.insertion_backend {
        outln!("  insertion:  {backend}")?;
    }
    if let Some(ibus) = &detail.ibus {
        outln!("  IBus:       {ibus}")?;
    }
    outln!("  sounds:     {}", if detail.sounds { "on" } else { "off" })?;
    outln!("  cleaning:   {}", detail.cleaning)?;
    outln!("  logging:    {}", detail.log.as_deref().unwrap_or("off"))?;
    outln!("  history:    {}", detail.history)?;
    if let Some(hotkey_backend) = &detail.hotkey_backend {
        outln!("  hotkey:     {hotkey_backend}")?;
    }
    Ok(())
}

/// Humanize a duration in seconds as `1h 23m`, `23m 5s`, or `5s`.
///
/// # Returns
///
/// The largest two non-zero units, or `0s` for a zero duration.
fn format_uptime(total_secs: u64) -> String {
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// Humanize a transcript's age as `format_uptime` output plus `" ago"`.
///
/// # Returns
///
/// e.g. `"12s ago"`, `"3m 5s ago"`, or `"1h 23m ago"`.
pub(super) fn format_age(age_secs: u64) -> String {
    format!("{} ago", format_uptime(age_secs))
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
