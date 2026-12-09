//! Application entry point and top-level command dispatch for the `parakit` binary.

use anyhow::{Context, Result};
use clap::Parser;
use crossbeam_channel::{bounded, unbounded};

mod cache_command;
mod config_command;
mod simulation;
use cache_command::run_cache_command;
use config_command::run_config_command;
use parakit::data_log::DataLogger;
use parakit::fetch::{self, FetchOptions, FetchSource};
use parakit::gguf;
use parakit::inference::{default_thread_count, DeviceMode, Engine, InferenceOptions};
use parakit::model;
use parakit::model::{BackendFamily, ModelPreset, ModelQuantization, ModelSelection};
use parakit::outln;
use parakit::rules;
use simulation::run_ptt_audio_simulation;
use std::ffi::{c_char, c_void, CStr};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use crate::cli::DesktopOptions;
use crate::cli::{Cli, Commands, DoctorCli, FetchCli, RulesArgs, RulesCli, RulesCommand, StartCli};
use crate::config::{self, ConfigFile};
use crate::daemon;
use crate::daemon::audio::AudioCapture;
use crate::daemon::engine_runtime::{check_device_request, validate_device_request, EngineRecipe};
use crate::daemon::hotkey::HotkeyBackend;
use crate::daemon::logging::{BannerInfo, LogLevel, Logger};
use crate::daemon::notifications::Notifier;
use crate::daemon::sounds::Sounds;
use crate::daemon::worker::{
    spawn_worker, WorkerCtx, WorkerEvent, WorkerSettings, WORKER_QUEUE_CAPACITY,
};
use crate::LaunchMode;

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
pub(crate) fn run(launch: LaunchMode) -> Result<()> {
    #[cfg(target_os = "linux")]
    daemon::audio::alsa::install_error_silencer();

    let (cli, checked_config) = if launch == LaunchMode::RestartWithPreflight {
        let checked = check_restart();
        daemon::ipc::report_preflight(checked.as_ref().err())?;
        let (cli, config) = checked?;
        (cli, Some(config))
    } else {
        (Cli::parse(), None)
    };
    let restarting = launch != LaunchMode::Initial;
    // Unconditional, CLI-only pass: keeps native ggml log filtering behavior
    // unchanged for the commands below that must not depend on config
    // parsing (see the load-order comment above the post-dispatch
    // `config::load()` call). `doctor`, `rules`, and the daemon bootstrap
    // path re-run this once config is available so a config
    // `daemon.verbose = true` also takes effect.
    configure_native_logging(cli.verbose);

    let launch_daemon = |start: &StartCli| {
        let result = run_daemon(&cli, start, restarting, checked_config);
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
            fetch::run(FetchOptions {
                force: fetch_cli.force,
                quiet: cli.quiet,
                verbose: cli.verbose,
                source,
            })?;
            Ok(())
        }
        Some(Commands::Cache(cache_cli)) => run_cache_command(cache_cli, cli.quiet),
        Some(Commands::Config(config_cli)) => run_config_command(config_cli, cli.quiet),
        Some(Commands::Doctor(doctor_cli)) => run_doctor(&cli, doctor_cli),
        Some(Commands::Rules(rules_cli)) => run_rules_command(&cli, rules_cli),
        Some(Commands::Status) => {
            daemon::ipc::run_client(daemon::ipc::IpcCommand::Status, cli.quiet, cli.verbose)
        }
        Some(Commands::Stop) => {
            daemon::ipc::run_client(daemon::ipc::IpcCommand::Stop, cli.quiet, cli.verbose)
        }
        Some(Commands::Restart) => {
            daemon::ipc::run_client(daemon::ipc::IpcCommand::Restart, cli.quiet, cli.verbose)
        }
        Some(Commands::CopyLast(history_ref)) => {
            let index = wire_history_index(history_ref.index)?;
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

fn check_restart() -> Result<(Cli, ConfigFile)> {
    let cli = Cli::try_parse().context("parse replacement daemon arguments")?;
    let default_start = StartCli::default();
    let start = match &cli.command {
        Some(Commands::Start(start)) if start.simulate_ptt_audio.is_empty() => start,
        None => &default_start,
        _ => anyhow::bail!("replacement launch arguments must start a daemon"),
    };
    let config = config::load()?;
    if !start.cleaning_overrides.disable_rule.is_empty() {
        let user_rules = config.effective_user_rules()?;
        for name in &start.cleaning_overrides.disable_rule {
            rules::assert_rule_name_exists(name, &user_rules)?;
        }
    }
    #[cfg(target_os = "linux")]
    let hotkey_backend = start.desktop.effective_hotkey_backend(&config);
    #[cfg(target_os = "linux")]
    {
        let focus_source = checked_focus_source(&start.desktop, &config, hotkey_backend)?;
        if !cfg!(feature = "ibus")
            && focus_source.hotkey_route == daemon::hotkey::LinuxHotkeyRoute::Ibus
        {
            anyhow::bail!("this build has no IBus support; rebuild with the ibus feature");
        }
        if !focus_source.uses_native() {
            daemon::session::ensure_x11_session_supported()?;
        }
    }
    ensure_model_prerequisites(start, &config)?;
    #[cfg(target_os = "linux")]
    if matches!(
        hotkey_backend.linux_route(),
        daemon::hotkey::LinuxHotkeyRoute::Ibus | daemon::hotkey::LinuxHotkeyRoute::EvdevProxy
    ) {
        // These probes do not claim input while the original daemon is running.
        daemon::preflight::ensure_hotkey_ready(hotkey_backend)?;
    }
    Ok((cli, config))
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
    let config = config::load()?;
    configure_native_logging(cli.effective_verbose(&config));
    let model = ensure_model_prerequisites(&StartCli::default(), &config);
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

fn ensure_model_prerequisites(start: &StartCli, config: &ConfigFile) -> Result<()> {
    match start.checked_model_selection(config)? {
        ModelSelection::Local(path) => validate_model_controls(start, &path)?,
        ModelSelection::Preset(preset) => {
            let models_dir = model::models_dir()?;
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
    hotkey_backend: HotkeyBackend,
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
    let config = config::load()?;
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
                if let Some(failure) = &cleaned.failure {
                    eprintln!("parakit: cleaning failed, raw text kept: {failure}");
                } else if !cleaned.rules_fired.is_empty() {
                    let fired: Vec<String> = cleaned
                        .rules_fired
                        .iter()
                        .map(|hit| format!("{}x{}", hit.name, hit.matches))
                        .collect();
                    outln!("Rules:   {}", fired.join(", "))?;
                }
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
        let preset = cli.model_preset.unwrap_or_default();
        if preset == ModelPreset::ParakeetV2 {
            anyhow::bail!("parakeet-v2 source rebuilding is not available; use its hosted Q8_0 or --quantize q6_k");
        }
        if preset == ModelPreset::ParakeetV3 {
            if cli.checkpoint_dir.is_some() {
                anyhow::bail!("--checkpoint-dir requires a Hugging Face checkpoint preset");
            }
            return Ok(FetchSource::OfficialNemo {
                keep_nemo: cli.keep_nemo,
                keep_f16: cli.keep_f16,
            });
        }
        if cli.keep_nemo {
            anyhow::bail!("--keep-nemo applies only to the parakeet-v3 source rebuild");
        }
        return Ok(FetchSource::PresetSource {
            preset,
            checkpoint_dir: cli.checkpoint_dir.clone(),
            keep_f16: cli.keep_f16,
        });
    }
    if cli.quantize == Some(ModelQuantization::Q6K) {
        return Ok(FetchSource::PresetQ6(cli.model_preset.unwrap_or_default()));
    }
    if let Some(preset) = cli.model_preset {
        return Ok(FetchSource::Preset(preset));
    }
    fetch::source_from_cli(cli.source.clone(), cli.file.clone(), cli.sha256.clone())
}

/// Run the push-to-talk daemon: the full startup sequence when no
/// subcommand is given, or when `start` is given explicitly.
///
/// # Errors
///
/// Returns an error when config loading, model loading, audio setup, or
/// daemon startup fails.
fn run_daemon(
    cli: &Cli,
    start: &StartCli,
    restarting: bool,
    checked_config: Option<ConfigFile>,
) -> Result<()> {
    // The hidden audio simulation is a one-shot worker validation, not a
    // daemon instance, so it intentionally does not participate in the
    // singleton lock.
    let _daemon_lock = if start.simulate_ptt_audio.is_empty() {
        match daemon::preflight::acquire_singleton_lock(restarting) {
            Ok(lock) => Some(lock),
            Err(err) if err.is::<daemon::preflight::DaemonAlreadyRunning>() => {
                if restarting {
                    return Err(err)
                        .context("replacement daemon could not acquire the startup lock");
                }
                ensure_existing_daemon_responsive(daemon::ipc::daemon_responsive()?)?;
                if start.has_runtime_overrides() {
                    eprintln!("parakit: already running; new startup options were not applied. Run `parakit stop`, then start again with the requested options");
                } else if !cli.quiet {
                    outln!("parakit: already running")?;
                }
                return Ok(());
            }
            Err(err) => return Err(err),
        }
    } else {
        None
    };

    // Beyond this point: `--simulate-ptt-audio` and full daemon bootstrap.
    // All of these merge CLI flags with the config file, loaded once here.
    let config = match checked_config {
        Some(config) => config,
        None => config::load()?,
    };
    let verbose = cli.effective_verbose(&config);
    configure_native_logging(verbose);
    let log = Arc::new(Logger::new(log_level(cli, &config)));
    #[cfg(target_os = "linux")]
    let hotkey_backend = start.desktop.effective_hotkey_backend(&config);
    #[cfg(not(target_os = "linux"))]
    let hotkey_backend = HotkeyBackend::Auto;
    let (worker_settings, log_summary) = resolve_worker_settings(start, &config);
    let paste_mode = worker_settings.paste_mode;
    let keep_transcript_clipboard = worker_settings.keep_transcript_clipboard;

    if let ModelSelection::Local(path) = start.effective_model_selection(&config)? {
        model::validate_model_file(&path)?;
    }

    if !start.simulate_ptt_audio.is_empty() {
        return run_ptt_audio_simulation(
            cli,
            start,
            &config,
            worker_settings,
            Arc::clone(&log),
            &start.simulate_ptt_audio,
        );
    }

    #[cfg(target_os = "linux")]
    if daemon::wsl::running_under_wsl() {
        log.warn(daemon::wsl::warning());
    }

    #[cfg(target_os = "linux")]
    let mut focus_source = checked_focus_source(&start.desktop, &config, hotkey_backend)?;
    #[cfg(target_os = "linux")]
    {
        if cfg!(feature = "ibus")
            && focus_source.hotkey_route == daemon::hotkey::LinuxHotkeyRoute::Ibus
        {
            focus_source.client = Some(daemon::desktop::ibus::IbusClient::start()?);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let focus_source = daemon::inject::FocusSource::default();

    daemon::preflight::ensure_hotkey_ready(hotkey_backend)?;
    log.verbose(format!(
        "parakit: hotkey preflight passed ({})",
        hotkey_backend.label()
    ));
    #[cfg(target_os = "linux")]
    focus_source
        .preflight()
        .context("text insertion preflight failed")?;
    #[cfg(not(target_os = "linux"))]
    daemon::inject::preflight(paste_mode).context("text insertion preflight failed")?;
    log.verbose("parakit: insertion preflight passed");

    let ipc_state = Arc::new(daemon::ipc::SharedState::with_history_limit(
        config.daemon.effective_transcript_history(),
    ));
    *ipc_state.focus_source.write() = focus_source.clone();
    // Register before the engine so reverse local-drop order releases the
    // native session before this guard on every failed-startup path.
    let worker_lifetime = ipc_state.shutdown.register();
    let notifier = Notifier::new(Arc::clone(&log));
    #[cfg(any(unix, target_os = "windows"))]
    let _ipc_server = daemon::ipc::spawn_server(
        Arc::clone(&ipc_state),
        paste_mode,
        keep_transcript_clipboard,
        Arc::clone(&log),
        notifier.clone(),
    )
    .context("start daemon control socket")?;

    let cleaner = build_cli_cleaner(start, &config)?;
    let sounds_enabled = start.effective_sounds_enabled(&config);
    let sounds = Sounds::new(sounds_enabled);

    let capture = AudioCapture::open(Arc::clone(&log), notifier.clone())?;
    let audio = capture.handle.clone();
    let mic_info = capture
        .mic_info()
        .context("audio manager started without reporting a microphone")?;
    warn_about_bluetooth_mic_if_needed(&log, &mic_info);

    // Keep control available during model download and loading, including stop.
    ipc_state.set_phase("preparing model");
    let opened = open_cli_engine(start, &config, verbose, cli.quiet, &log, Some(&ipc_state));
    if ipc_state.shutdown_accepted() {
        // An IPC thread owns teardown. Release the engine before its lifetime
        // guard, then let IPC send its reply and end the process.
        drop(opened);
        drop(worker_lifetime);
        loop {
            std::thread::park();
        }
    }
    let OpenedEngine {
        model_path,
        engine,
        device_summary,
        recipe,
    } = opened?;
    let cleaner = active_cli_cleaner(cleaner, start, &config, engine.backend_family());
    let model_dtype = model_dtype_label(&model_path);
    let context_shortcut_enabled = engine
        .backend_family()
        .is_some_and(BackendFamily::supports_prior_context)
        && config
            .qwen
            .context_shortcut_enabled(config.daemon.effective_transcript_history());

    // Resolve startup metadata once for the banner and IPC status.
    let model_name = model_file_name(&model_path);
    let cleaning_summary = match cleaner.as_deref() {
        Some(c) => format!(
            "on ({}, {} rules{})",
            c.profile(),
            c.active_rule_count(),
            if c.drops_trailing_period() {
                ""
            } else {
                ", keeps trailing period"
            }
        ),
        None => "off".to_string(),
    };
    #[cfg(target_os = "linux")]
    let hotkey_backend_label = Some(hotkey_backend.label());
    #[cfg(not(target_os = "linux"))]
    let hotkey_backend_label = None;
    let daemon_info = daemon::ipc::DaemonInfo {
        pid: std::process::id(),
        model_name,
        model_preset: recipe.model_preset.map(|preset| preset.id().to_owned()),
        qwen_language: engine
            .qwen_options()
            .map(|options| {
                options
                    .normalized_language()
                    .map(|language| language.unwrap_or_else(|| "auto".to_owned()))
            })
            .transpose()
            .map_err(anyhow::Error::msg)?,
        qwen_max_new_tokens: engine.qwen_options().map(|options| options.max_new_tokens),
        dtype: model_dtype,
        mic_summary: mic_info.summary(),
        backend: engine.backend().to_string(),
        device: device_summary,
        threads: engine.threads(),
        paste_mode: paste_mode.label(),
        cleaning_summary,
        sounds_on: sounds_enabled,
        log_summary,
        hotkey_backend_label,
    };
    log.banner(BannerInfo {
        daemon: &daemon_info,
        model_path: &model_path,
        mic: &mic_info,
        insertion: {
            #[cfg(target_os = "linux")]
            {
                format!(
                    "Linux backend={} ({} policy; legacy clipboard={})",
                    focus_source.backend.label(),
                    daemon_info.paste_mode,
                    if keep_transcript_clipboard {
                        "keep transcript"
                    } else {
                        "restore previous"
                    }
                )
            }
            #[cfg(not(target_os = "linux"))]
            {
                format!(
                    "batch paste ({}, {})",
                    daemon_info.paste_mode,
                    if keep_transcript_clipboard {
                        "keep transcript clipboard"
                    } else {
                        "restore clipboard"
                    }
                )
            }
        },
    });
    ipc_state.set_info(daemon_info);

    // The worker exclusively owns the engine's Send, non-Sync native session.
    // Only this thread transcribes; the hotkey path posts channel transitions.
    let (tx, rx) = bounded::<WorkerEvent>(WORKER_QUEUE_CAPACITY);
    let worker = spawn_worker(WorkerCtx {
        engine,
        recipe,
        settings: worker_settings,
        cleaner,
        sounds: sounds.clone(),
        log: Arc::clone(&log),
        notifier: notifier.clone(),
        state: Arc::clone(&ipc_state),
        insert_transcripts: true,
        rx,
        lifetime: worker_lifetime,
    });
    let (hotkey_tx, hotkey_rx) = unbounded();
    let coordinator = match daemon::recording::spawn_recording_coordinator(
        hotkey_rx,
        tx,
        audio,
        Arc::clone(&log),
        Arc::clone(&ipc_state.activity),
        focus_source.clone(),
    )
    .context("spawn recording coordinator")
    {
        Ok(coordinator) => coordinator,
        Err(err) => {
            log.error(&format!("{err:#}"));
            if restarting {
                Notifier::replacement_failed(&err);
            }
            ipc_state.shutdown.exit_after_worker(&ipc_state.activity, 1);
        }
    };

    // Hotkey grab loop. Blocks forever (until grab returns or process exits).
    ipc_state.set_phase("idle");
    ipc_state.activity.ready();
    #[cfg(target_os = "linux")]
    if let Some(client) = &focus_source.client {
        client.set_ptt_sender(Some(hotkey_tx.clone()), context_shortcut_enabled);
        client.set_ready(true);
    }
    log.ready(restarting);

    let hotkey_result = daemon::hotkey::run_grab_loop(
        hotkey_tx,
        hotkey_backend,
        context_shortcut_enabled,
        Arc::clone(&log),
    );
    finish_hotkey_loop(hotkey_result, &ipc_state, restarting);

    #[cfg(target_os = "linux")]
    if let Some(client) = &focus_source.client {
        client.set_ready(false);
        client.set_ptt_sender(None, false);
    }

    // Tear down.
    let _ = coordinator.join();
    let _ = worker.join();
    Ok(())
}

fn ensure_existing_daemon_responsive(responsive: bool) -> Result<()> {
    anyhow::ensure!(
        responsive,
        "daemon singleton lock is held, but its control endpoint is unavailable; retry shortly or inspect the parakit process"
    );
    Ok(())
}

/// Release worker-owned native resources before exiting on a hotkey failure.
///
/// # Arguments
///
/// * `result` - Outcome of the blocking hotkey loop.
/// * `state` - Shared daemon state used to coordinate worker shutdown.
/// * `restarting` - Whether to notify the desktop before the replacement exits.
pub(crate) fn finish_hotkey_loop(
    result: Result<(), daemon::hotkey::HotkeyLoopFailed>,
    state: &daemon::ipc::SharedState,
    restarting: bool,
) {
    if let Err(error) = result {
        if restarting {
            Notifier::replacement_failed(&error.0);
        }
        state.shutdown.exit_after_worker(&state.activity, 2);
    }
}

/// Convert the CLI's 1-based `copy-last` index into the wire protocol's
/// 0-based index.
///
/// # Returns
///
/// `0` (most recent) when `index` is `None`, otherwise `index - 1`.
///
/// # Errors
///
/// Returns an error when `index` is `Some(0)`: transcript numbering starts
/// at 1.
fn wire_history_index(index: Option<usize>) -> Result<usize> {
    match index {
        None => Ok(0),
        Some(0) => anyhow::bail!("transcript index starts at 1; 1 is the most recent"),
        Some(n) => Ok(n - 1),
    }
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

/// Warn when the selected microphone appears to be Bluetooth.
///
/// # Arguments
///
/// * `log` - Logger used for the warning.
/// * `mic_info` - Selected microphone metadata.
fn warn_about_bluetooth_mic_if_needed(log: &Logger, mic_info: &daemon::audio::MicInfo) {
    if mic_info.looks_bluetooth() {
        log.warn(format!(
            "selected microphone appears to be Bluetooth ({}); use a wired or local mic if latency or quality is poor",
            mic_info.name
        ));
    }
}

/// Resolve the worker settings and matching banner/status logging description.
///
/// # Returns
///
/// The shared effective settings and an optional JSONL destination label.
fn resolve_worker_settings(
    start: &StartCli,
    config: &ConfigFile,
) -> (WorkerSettings, Option<String>) {
    let log_dir = start.effective_log_dir(config);
    let log_summary = log_dir
        .as_ref()
        .map(|dir| format!("JSONL to {}", dir.display()));
    (
        WorkerSettings {
            model_idle_minutes: start.effective_model_idle_minutes(config),
            data_log: log_dir.map(|dir| Arc::new(DataLogger::new(dir))),
            paste_mode: start.desktop.effective_paste_mode(config),
            keep_transcript_clipboard: start.effective_keep_transcript_clipboard(config),
            context_on_default_hotkey: config.qwen.context_on_default_hotkey(),
            context_dictations: config.qwen.context_dictations(),
            context_max_age: Duration::from_secs(config.qwen.context_max_age_minutes() * 60),
        },
        log_summary,
    )
}

fn build_cli_cleaner(start: &StartCli, config: &ConfigFile) -> Result<Option<rules::Cleaner>> {
    let backend = match start.effective_model_selection(config)? {
        ModelSelection::Preset(preset) => Some(preset.backend()),
        ModelSelection::Local(_) => None,
    };
    rules::build_cleaner(
        !start.effective_cleaning_enabled(config, backend),
        start.effective_cleaning_profile(config),
        start
            .cleaning_overrides
            .effective_drops_trailing_period(config),
        config.cleaning.number_threshold,
        &config.cleaning.repetition_exceptions,
        &start.cleaning_overrides.effective_disabled_rules(config),
        &config.effective_user_rules()?,
    )
}

fn active_cli_cleaner(
    cleaner: Option<rules::Cleaner>,
    start: &StartCli,
    config: &ConfigFile,
    backend: Option<BackendFamily>,
) -> Option<Arc<rules::Cleaner>> {
    // Local model families are known once the session opens. Rules must be
    // validated before model acquisition, even when the cleaner ends up off.
    cleaner
        .filter(|_| start.effective_cleaning_enabled(config, backend))
        .map(Arc::new)
}

/// Build the cleaner for `rules list`/`rules test`. Unlike [`build_cli_cleaner`],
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

fn model_dtype_label(path: &std::path::Path) -> String {
    let dtype = gguf::dtype_label(path);
    let size = path
        .metadata()
        .ok()
        .map(|meta| format!(" ({})", format_file_size(meta.len())))
        .unwrap_or_default();
    format!("{dtype}{size}")
}

fn open_cli_engine(
    start: &StartCli,
    config: &ConfigFile,
    verbose: bool,
    fetch_quiet: bool,
    log: &Logger,
    ipc_state: Option<&daemon::ipc::SharedState>,
) -> Result<OpenedEngine> {
    let cancelled = || ipc_state.is_some_and(|state| state.shutdown.requested());
    let engine_config = resolve_engine_config(
        start,
        config,
        |preset, quantization| {
            fetch::ensure_preset_model_with_quantization_guard(
                preset,
                quantization,
                fetch_quiet,
                verbose,
                || {
                    ipc_state
                        .map(daemon::ipc::SharedState::begin_quantization)
                        .transpose()
                },
                ipc_state.map(|_| &cancelled as &dyn Fn() -> bool),
            )
        },
        log,
    )?;
    let model_path = engine_config.model_path;
    let recipe = EngineRecipe {
        model_path: std::path::absolute(&model_path)?,
        model_preset: engine_config.model_preset,
        threads: engine_config.threads,
        device_mode: engine_config.device_mode,
        backend: None,
        inference: engine_config.inference,
        verbose,
    };
    let (engine, device_summary) = recipe.open(log)?;
    let recipe = EngineRecipe {
        backend: engine.backend_family(),
        ..recipe
    };
    Ok(OpenedEngine {
        model_path,
        engine,
        device_summary,
        recipe,
    })
}

struct OpenedEngine {
    recipe: EngineRecipe,
    model_path: PathBuf,
    engine: Engine,
    device_summary: String,
}

#[derive(Debug)]
struct EngineConfig {
    model_path: PathBuf,
    model_preset: Option<ModelPreset>,
    threads: usize,
    device_mode: DeviceMode,
    inference: InferenceOptions,
}

fn resolve_engine_config<F>(
    start: &StartCli,
    config: &ConfigFile,
    fetch_default_model: F,
    log: &Logger,
) -> Result<EngineConfig>
where
    F: FnOnce(ModelPreset, ModelQuantization) -> Result<PathBuf>,
{
    resolve_engine_config_with_validator(start, config, fetch_default_model, |device_mode| {
        validate_device_request(device_mode, log)
    })
}

fn resolve_engine_config_with_validator<F, V>(
    start: &StartCli,
    config: &ConfigFile,
    fetch_default_model: F,
    validate_device: V,
) -> Result<EngineConfig>
where
    F: FnOnce(ModelPreset, ModelQuantization) -> Result<PathBuf>,
    V: FnOnce(DeviceMode) -> Result<()>,
{
    let device_mode = start.effective_device(config);
    let inference = start.effective_inference_options(config)?;
    let selection = start.checked_model_selection(config)?;
    let quantization = start.effective_quantization(config);
    validate_device(device_mode)?;
    let model_preset = match &selection {
        ModelSelection::Preset(preset) => Some(*preset),
        ModelSelection::Local(_) => None,
    };
    let model_path = match selection {
        ModelSelection::Local(path) => path,
        ModelSelection::Preset(preset) => fetch_default_model(preset, quantization)?,
    };
    if start.has_backend_controls() {
        validate_model_controls(start, &model_path)?;
    }
    let threads = start
        .effective_threads(config)
        .map(NonZeroUsize::get)
        .unwrap_or_else(default_thread_count);
    Ok(EngineConfig {
        model_path,
        model_preset,
        threads,
        device_mode,
        inference,
    })
}

fn validate_model_controls(start: &StartCli, path: &Path) -> Result<()> {
    model::validate_model_file(path)?;
    if start.has_backend_controls() {
        let path = path.to_str().context("model path is not valid UTF-8")?;
        let backend = crispasr::Session::detect_backend(path).map_err(anyhow::Error::msg)?;
        start.check_backend_controls(BackendFamily::from_crispasr_str(&backend), Some(&backend))?;
    }
    Ok(())
}

fn log_level(cli: &Cli, config: &ConfigFile) -> LogLevel {
    if cli.quiet {
        LogLevel::Quiet
    } else if cli.effective_verbose(config) {
        LogLevel::Verbose
    } else {
        LogLevel::Normal
    }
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
