//! Application entry point and top-level command dispatch for the `parakit` binary.

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser};

mod cache_command;
mod config_command;
mod simulation;
/// Startup and shutdown of the push-to-talk daemon.
pub(crate) mod start;
use cache_command::run_cache_command;
use config_command::run_config_command;
use parakit::fetch::{self, FetchOptions, FetchSource};
use parakit::models::gguf;
use parakit::models::{BackendFamily, ModelPreset, ModelQuantization, ModelSelection};
use parakit::outln;
use parakit::rules;
use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

#[cfg(target_os = "linux")]
use crate::cli::DesktopOptions;
use crate::cli::{Cli, Commands, DoctorCli, FetchCli, RulesArgs, RulesCli, RulesCommand, StartCli};
use crate::config::{self, ConfigFile};
use crate::daemon;
use crate::daemon::engine_runtime::check_device_request;
#[cfg(not(target_os = "linux"))]
use crate::daemon::hotkey::HotkeyBackend;
use crate::daemon::notifications::Notifier;

const GGML_LOG_LEVEL_NONE: i32 = 0;
const GGML_LOG_LEVEL_WARN: i32 = 3;
const GGML_LOG_LEVEL_CONT: i32 = 5;
static NATIVE_LOG_MIN_LEVEL: AtomicI32 = AtomicI32::new(GGML_LOG_LEVEL_WARN);
static NATIVE_LOG_LAST_ALLOWED: AtomicBool = AtomicBool::new(false);

type CrispAsrLogCallback = Option<extern "C" fn(i32, *const c_char, *mut c_void)>;

extern "C" {
    fn whisper_log_set(log_callback: CrispAsrLogCallback, user_data: *mut c_void);
}

/// Parse CLI arguments and run the requested command or daemon mode.
///
/// # Returns
///
/// Returns `Ok(())` after the selected command completes or the daemon shuts down.
///
/// # Errors
///
/// Returns an error when CLI command execution, model loading, audio setup, or daemon startup fails.
pub(crate) fn run() -> Result<()> {
    #[cfg(target_os = "linux")]
    daemon::audio::alsa::install_error_silencer();

    let (restarting, args) = crate::launch_args();
    let parsed = Cli::try_parse_from(std::env::args_os().take(1).chain(args))
        .map_err(parakit::models::ModelArgs::explain_error);
    let (cli, checked_config) = if restarting {
        let checked = parsed
            .context("parse replacement daemon arguments")
            .and_then(start::check_restart);
        daemon::ipc::report_preflight(checked.as_ref().err())?;
        let (cli, config) = checked?;
        (cli, Some(config))
    } else {
        match parsed {
            Ok(cli) => (cli, None),
            Err(err) if err.kind() == clap::error::ErrorKind::DisplayVersion => {
                let short = Cli::command().render_version();
                // Only the long form offers to compare versions with a live daemon.
                if err.to_string() != short && !daemon::ipc::daemon_responsive().unwrap_or(false) {
                    return parakit::output::write_stdout(format_args!("{short}"));
                }
                err.exit()
            }
            Err(err) => err.exit(),
        }
    };
    // Unconditional, CLI-only pass: keeps native ggml log filtering behavior
    // unchanged for the commands below that must not depend on config
    // parsing (see the load-order comment above the post-dispatch
    // `config::load` call). `doctor`, `rules`, and the daemon bootstrap
    // path re-run this once config is available so a config
    // `daemon.verbose = true` also takes effect.
    configure_native_logging(cli.verbose);

    let launch_daemon = |start: &StartCli| {
        let result = start::run_daemon(&cli, start, checked_config);
        if restarting {
            result.inspect_err(Notifier::replacement_failed)
        } else {
            result
        }
    };
    // Dispatch helper commands without loading config first. This lets users
    // control the daemon or repair a broken config file. Doctor and rules
    // load config themselves for the same effective values as the daemon.
    match &cli.command {
        #[cfg(target_os = "linux")]
        Some(Commands::Ibus(ibus_cli)) => crate::ibus_command::run(ibus_cli, cli.quiet),
        Some(Commands::Fetch(fetch_cli)) => {
            let source = resolve_fetch_source(fetch_cli)?;
            fetch::run(
                FetchOptions {
                    force: fetch_cli.force,
                    quiet: cli.quiet,
                    verbose: cli.verbose,
                    source,
                },
                cli.models_dir.as_deref(),
            )?;
            Ok(())
        }
        Some(Commands::Cache(cache_cli)) => run_cache_command(&cli, cache_cli),
        Some(Commands::Config(config_cli)) => run_config_command(&cli, config_cli),
        Some(Commands::Doctor(doctor_cli)) => run_doctor(&cli, doctor_cli),
        Some(Commands::Rules(rules_cli)) => run_rules_command(&cli, rules_cli),
        Some(Commands::Status) => {
            daemon::ipc::run_client(daemon::ipc::IpcCommand::Status, cli.quiet, cli.verbose)
        }
        Some(Commands::Stop) => {
            daemon::ipc::run_client(daemon::ipc::IpcCommand::Stop, cli.quiet, cli.verbose)
        }
        Some(Commands::Restart) => {
            if cli.config.is_some() || cli.models_dir.is_some() {
                anyhow::bail!(
                    "`parakit restart` reuses the original paths. To change --config or \
                     --models-dir, run `parakit stop`, then `parakit start` with the new options"
                );
            }
            daemon::ipc::run_client(daemon::ipc::IpcCommand::Restart, cli.quiet, cli.verbose)
        }
        Some(Commands::CopyLast(history_ref)) => {
            let index = match history_ref.index {
                None => 0,
                Some(0) => anyhow::bail!("transcript index starts at 1; 1 is the most recent"),
                Some(n) => n - 1,
            };
            daemon::ipc::run_client(
                daemon::ipc::IpcCommand::CopyLast { index },
                cli.quiet,
                cli.verbose,
            )
        }
        Some(Commands::History(history_cli)) => {
            let limit = wire_history_limit(history_cli.limit)?;
            daemon::ipc::run_history(
                limit,
                history_cli.plain,
                history_cli.text.map(std::num::NonZeroUsize::get),
                cli.quiet,
            )
        }
        Some(Commands::TestPaste(test_paste)) => daemon::ipc::run_client(
            daemon::ipc::IpcCommand::TestPaste {
                text: test_paste.text.clone(),
            },
            cli.quiet,
            cli.verbose,
        ),
        Some(Commands::Start(start)) => launch_daemon(start),
        None => launch_daemon(&StartCli::default()),
    }
}

/// Run the `doctor` preflight checks.
///
/// Loads config itself (unlike most other subcommands) because it reports
/// the same model and desktop settings the daemon would use.
///
/// # Errors
///
/// Returns an error when the config file fails to load or parse.
fn run_doctor(cli: &Cli, doctor_cli: &DoctorCli) -> Result<()> {
    let config = config::load(cli.config.as_deref())?;
    configure_native_logging(cli.effective_verbose(&config));
    let model =
        ensure_model_prerequisites(&StartCli::default(), &config, cli.models_dir.as_deref());
    let paste_mode = doctor_cli.desktop.effective_paste_mode(&config);
    #[cfg(target_os = "linux")]
    let hotkey_backend = doctor_cli.desktop.effective_hotkey_backend(&config);
    #[cfg(not(target_os = "linux"))]
    let hotkey_backend = HotkeyBackend::Auto;
    #[cfg(target_os = "linux")]
    let focus_source = checked_focus_source(&doctor_cli.desktop, &config, hotkey_backend)?;
    #[cfg(not(target_os = "linux"))]
    let focus_source = daemon::inject::FocusSource::default();
    let ok = daemon::preflight::print_doctor(
        cli.quiet,
        cli.effective_verbose(&config),
        paste_mode,
        doctor_cli.deep,
        hotkey_backend,
        &focus_source,
        &model,
    );
    if ok {
        return Ok(());
    }
    std::process::exit(1);
}

fn inspect_model_backend(path: &Path) -> Result<String> {
    daemon::stderr::with_stderr_suppressed(|| parakit::inference::detect_model_backend(path))
}

fn ensure_model_prerequisites(
    start: &StartCli,
    config: &ConfigFile,
    cache_override: Option<&Path>,
) -> Result<()> {
    match start.checked_model_selection(config)? {
        ModelSelection::Local(path) => {
            // A replacement must still catch unreadable metadata before the
            // running daemon gives up its lock. Unsupported hints are harmless.
            if start.model_args.has_inference_overrides() {
                inspect_model_backend(&path)?;
            } else {
                parakit::models::cache::validate_model_file(&path)?;
            }
        }
        ModelSelection::Preset(preset) => {
            let models_dir = parakit::models::cache::models_dir(cache_override)?;
            if start.effective_quantization(config) == ModelQuantization::Q6K {
                fetch::ensure_q6_quantizer(&models_dir, preset)?;
            }
        }
    };
    check_device_request(start.effective_device(config))
}

#[cfg(target_os = "linux")]
fn checked_focus_source(
    desktop: &DesktopOptions,
    config: &ConfigFile,
    hotkey_backend: daemon::hotkey::HotkeyBackend,
) -> Result<daemon::inject::FocusSource> {
    let source = daemon::inject::FocusSource {
        backend: desktop.effective_insertion_backend(config),
        mode: desktop.effective_paste_mode(config),
        hotkey_route: hotkey_backend.linux_route(),
        client: None,
    };
    source.validate_options()?;
    Ok(source)
}

/// Run `rules list` or `rules test`, defaulting to `list` when no rules
/// subcommand is given.
///
/// Loads config itself (unlike most other subcommands) for the same reason
/// as `doctor`: it needs `cleaning.profile`/`cleaning.disabled_rules`
/// fallbacks and `[[rules.user]]` entries.
///
/// # Errors
///
/// Returns an error when the config file fails to load or parse, or when an
/// unknown rule name is disabled or a user rule is invalid.
fn run_rules_command(cli: &Cli, rules_cli: &RulesCli) -> Result<()> {
    let config = config::load(cli.config.as_deref())?;
    configure_native_logging(cli.effective_verbose(&config));
    let default_command = RulesCommand::List(RulesArgs::default());
    match rules_cli.command.as_ref().unwrap_or(&default_command) {
        RulesCommand::List(args) => {
            rules::print_rule_list(
                args.effective_cleaning_profile(&config),
                args.cleaning_overrides
                    .effective_drops_trailing_period(&config),
                &args.cleaning_overrides.effective_disabled_rules(&config),
                &config.effective_user_rules()?,
                cli.quiet,
            )?;
            Ok(())
        }
        RulesCommand::Test { input, args } => {
            let cleaner = build_rules_cleaner(args, &config)?;
            let raw = input.as_str();
            let cleaned = cleaner.clean(raw);
            if !cli.quiet {
                outln!("Raw:     {}", raw)?;
                outln!("Clean:   {}", cleaned.text)?;
            }
            if let Some(failure) = &cleaned.failure {
                eprintln!("parakit: cleaning failed, raw text kept: {failure}");
            } else if !cli.quiet && !cleaned.rules_fired.is_empty() {
                let fired: Vec<String> = cleaned
                    .rules_fired
                    .iter()
                    .map(|hit| format!("{}x{}", hit.name, hit.matches))
                    .collect();
                outln!("Rules:   {}", fired.join(", "))?;
            }
            Ok(())
        }
    }
}

/// Resolve source rebuilding independently of daemon configuration.
///
/// # Errors
/// Returns an error for source-only options that do not apply to the selected model.
fn resolve_fetch_source(cli: &FetchCli) -> Result<FetchSource> {
    if cli.from_source {
        use parakit::models::CheckpointSource;
        let preset = cli.model_preset.unwrap_or_default();
        return match preset.checkpoint_source() {
            CheckpointSource::HostedOnly => anyhow::bail!("{preset} source rebuilding is not available; use its hosted Q8_0 or --quantize q6_k"),
            CheckpointSource::OfficialNemo if cli.checkpoint_dir.is_some() => {
                anyhow::bail!("--checkpoint-dir requires a Hugging Face checkpoint preset")
            }
            CheckpointSource::OfficialNemo => Ok(FetchSource::OfficialNemo {
                keep_nemo: cli.keep_nemo,
                keep_f16: cli.keep_f16,
            }),
            CheckpointSource::Hub { .. } if cli.keep_nemo => {
                anyhow::bail!("--keep-nemo applies only to the parakeet-v3 source rebuild")
            }
            CheckpointSource::Hub { .. } => Ok(FetchSource::PresetSource {
                preset,
                checkpoint_dir: cli.checkpoint_dir.clone(),
                keep_f16: cli.keep_f16,
            }),
        };
    }
    if cli.quantize == Some(ModelQuantization::Q6K) {
        return Ok(FetchSource::PresetQ6(cli.model_preset.unwrap_or_default()));
    }
    if let Some(preset) = cli.model_preset {
        return Ok(FetchSource::Preset(preset));
    }
    fetch::source_from_cli(cli.source.clone(), cli.file.clone(), cli.sha256.clone())
}

/// Reject `history --limit 0` before it reaches the daemon.
///
/// Without this check, `--limit 0` sails through to `history_snapshot` and
/// comes back as an empty list, which `print_history` then reports as "no
/// transcripts remembered in this daemon session" — a lie when the daemon
/// does remember transcripts and the caller simply asked for zero of them.
///
/// # Arguments
///
/// * `limit` - Value of `--limit` as parsed from the CLI.
///
/// # Returns
///
/// `limit` unchanged: `None`, or `Some(n)` with `n >= 1`.
///
/// # Errors
///
/// Returns an error when `limit` is `Some(0)`.
fn wire_history_limit(limit: Option<usize>) -> Result<Option<usize>> {
    match limit {
        Some(0) => anyhow::bail!("history --limit must be at least 1"),
        other => Ok(other),
    }
}

fn configure_native_logging(verbose: bool) {
    let min_level = if verbose {
        GGML_LOG_LEVEL_NONE
    } else {
        GGML_LOG_LEVEL_WARN
    };
    NATIVE_LOG_MIN_LEVEL.store(min_level, Ordering::Relaxed);
    NATIVE_LOG_LAST_ALLOWED.store(false, Ordering::Relaxed);
    unsafe {
        // CrispASR/ggml exposes one process-global logger on every supported
        // platform. Install it unconditionally so non-verbose daemon output
        // keeps native INFO/DEBUG chatter out of stderr while preserving WARN/ERROR.
        whisper_log_set(Some(parakit_native_log_callback), std::ptr::null_mut());
    }
}

extern "C" fn parakit_native_log_callback(
    level: i32,
    text: *const c_char,
    _user_data: *mut c_void,
) {
    if text.is_null() {
        return;
    }
    let min_level = NATIVE_LOG_MIN_LEVEL.load(Ordering::Relaxed);
    let last_allowed = NATIVE_LOG_LAST_ALLOWED.load(Ordering::Relaxed);
    let decision = native_log_decision(level, min_level, last_allowed);
    if let Some(next_last_allowed) = decision.next_last_allowed {
        NATIVE_LOG_LAST_ALLOWED.store(next_last_allowed, Ordering::Relaxed);
    }
    if !decision.allowed {
        return;
    }
    let bytes = unsafe { CStr::from_ptr(text) }.to_bytes();
    let _ = std::io::Write::write_all(&mut std::io::stderr().lock(), bytes);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NativeLogDecision {
    allowed: bool,
    next_last_allowed: Option<bool>,
}

fn native_log_decision(level: i32, min_level: i32, last_allowed: bool) -> NativeLogDecision {
    if level == GGML_LOG_LEVEL_CONT {
        return NativeLogDecision {
            allowed: last_allowed,
            next_last_allowed: None,
        };
    }

    let allowed = level >= min_level;
    NativeLogDecision {
        allowed,
        next_last_allowed: Some(allowed),
    }
}

/// Build the cleaner for `rules list`/`rules test`. Unlike [`start::build_cli_cleaner`],
/// cleaning is never disabled here: there is no `--cleaning`/`--no-cleaning`
/// under `rules`, since testing or listing rules with cleaning off is
/// meaningless.
fn build_rules_cleaner(args: &RulesArgs, config: &ConfigFile) -> Result<rules::Cleaner> {
    rules::build_enabled_cleaner(
        args.effective_cleaning_profile(config),
        args.cleaning_overrides
            .effective_drops_trailing_period(config),
        config.cleaning.number_threshold,
        &config.cleaning.repetition_exceptions,
        &args.cleaning_overrides.effective_disabled_rules(config),
        &config.effective_user_rules()?,
    )
}

fn model_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

fn format_file_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.0} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", bytes / 1000)
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod app_tests;
