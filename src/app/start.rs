//! Daemon startup, replacement preflight, and worker setup.

#[cfg(target_os = "linux")]
use super::checked_focus_source;
use super::{
    configure_native_logging, ensure_model_prerequisites, format_file_size, model_file_name,
    simulation::run_ptt_audio_simulation, validate_model_controls,
};
use crate::cli::{Cli, Commands, StartCli};
use crate::config::{self, ConfigFile};
use crate::daemon;
use crate::daemon::audio::AudioCapture;
use crate::daemon::engine_runtime::{validate_device_request, EngineRecipe};
#[cfg(not(target_os = "linux"))]
use crate::daemon::hotkey::HotkeyBackend;
use crate::daemon::logging::{BannerInfo, LogLevel, Logger};
use crate::daemon::notifications::Notifier;
use crate::daemon::sounds::Sounds;
use crate::daemon::worker::{
    spawn_worker, WorkerCtx, WorkerEvent, WorkerSettings, WORKER_QUEUE_CAPACITY,
};
use anyhow::{Context, Result};
use clap::Parser;
use crossbeam_channel::{bounded, unbounded};
use parakit::data_log::DataLogger;
use parakit::fetch;
use parakit::inference::{default_thread_count, DeviceMode, Engine, InferenceOptions};
use parakit::models::gguf;
use parakit::models::{ModelPreset, ModelQuantization, ModelSelection};
use parakit::{outln, rules};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Validate the replacement launch before the current daemon relinquishes its lock.
///
/// # Returns
/// The original launch arguments and the config checked for this restart.
///
/// # Errors
/// Reports invalid arguments, configuration, or unavailable startup prerequisites.
pub(super) fn check_restart() -> Result<(Cli, ConfigFile)> {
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

/// Run the push-to-talk daemon: the full startup sequence when no
/// subcommand is given, or when `start` is given explicitly.
///
/// # Arguments
/// * `cli` - Process-wide output options.
/// * `start` - Daemon options or the defaults for a bare invocation.
/// * `restarting` - Wait for the previous daemon to release its lock.
/// * `checked_config` - Configuration already approved during replacement preflight.
///
/// # Returns
/// Success after normal shutdown, an existing instance check, or WAV simulation.
///
/// # Errors
///
/// Returns an error when config loading, model loading, audio setup, or
/// daemon startup fails.
pub(super) fn run_daemon(
    cli: &Cli,
    start: &StartCli,
    restarting: bool,
    checked_config: Option<ConfigFile>,
) -> Result<()> {
    // The hidden audio simulation is a one-shot worker validation, not a
    // daemon instance, so it intentionally does not participate in the
    // singleton lock.
    let _daemon_lock = if start.simulate_ptt_audio.is_empty() {
        match daemon::instance::acquire_singleton_lock(restarting) {
            Ok(lock) => Some(lock),
            Err(err) if err.is::<daemon::instance::DaemonAlreadyRunning>() => {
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
    let log = Arc::new(Logger::new(if cli.quiet {
        LogLevel::Quiet
    } else if verbose {
        LogLevel::Verbose
    } else {
        LogLevel::Normal
    }));
    #[cfg(target_os = "linux")]
    let hotkey_backend = start.desktop.effective_hotkey_backend(&config);
    #[cfg(not(target_os = "linux"))]
    let hotkey_backend = HotkeyBackend::Auto;
    let (worker_settings, log_summary) = resolve_worker_settings(start, &config);
    let paste_mode = worker_settings.paste_mode;
    let keep_transcript_clipboard = worker_settings.keep_transcript_clipboard;

    if let ModelSelection::Local(path) = start.effective_model_selection(&config)? {
        parakit::models::cache::validate_model_file(&path)?;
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

    let cleaner = build_cli_cleaner(start, &config)?.map(Arc::new);
    let sounds_enabled = start.effective_sounds_enabled(&config);
    let sounds = Sounds::new(sounds_enabled);

    let capture = AudioCapture::open(Arc::clone(&log), notifier.clone())?;
    let audio = capture.handle.clone();
    let mic_info = capture
        .mic_info()
        .context("audio manager started without reporting a microphone")?;
    if mic_info.looks_bluetooth() {
        log.warn(format!(
            "selected microphone appears to be Bluetooth ({}); use a wired or local mic if latency or quality is poor",
            mic_info.name
        ));
    }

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
    let dtype = gguf::dtype_label(&model_path);
    let size = model_path
        .metadata()
        .ok()
        .map(|meta| format!(" ({})", format_file_size(meta.len())))
        .unwrap_or_default();
    let model_dtype = format!("{dtype}{size}");
    let context_shortcut_enabled = engine.supports_prior_context()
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
            .map(parakit::models::qwen::QwenOptions::language_label),
        qwen_max_new_tokens: engine.qwen_options().map(|options| options.max_new_tokens),
        cohere_language: engine
            .cohere_options()
            .map(parakit::models::cohere::CohereOptions::language_label),
        cohere_transcript_mode: engine
            .cohere_options()
            .map(|options| options.transcript_mode.as_str()),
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

/// Build the cleaner shared by daemon startup and WAV simulation.
///
/// # Arguments
/// * `start` - Command-line cleaning overrides.
/// * `config` - Cleaning defaults and user-defined rules.
///
/// # Returns
/// The configured cleaner, or `None` when cleaning is disabled.
///
/// # Errors
/// Reports invalid rule names or definitions.
pub(super) fn build_cli_cleaner(
    start: &StartCli,
    config: &ConfigFile,
) -> Result<Option<rules::Cleaner>> {
    rules::build_cleaner(
        !start.effective_cleaning_enabled(config),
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

/// Acquire, open and warm the model for daemon startup or WAV simulation.
///
/// # Arguments
/// * `start` - Model and inference overrides.
/// * `config` - Configured daemon defaults.
/// * `verbose` - Enable native loader diagnostics.
/// * `fetch_quiet` - Suppress model acquisition progress.
/// * `log` - Destination for startup and readiness messages.
/// * `ipc_state` - Daemon shutdown and quantization coordination, absent in simulation.
///
/// # Returns
/// The live engine and the recipe for subsequent idle reloads.
///
/// # Errors
/// Reports invalid options or failures during acquisition, loading or warmup.
pub(super) fn open_cli_engine(
    start: &StartCli,
    config: &ConfigFile,
    verbose: bool,
    fetch_quiet: bool,
    log: &Logger,
    ipc_state: Option<&daemon::ipc::SharedState>,
) -> Result<OpenedEngine> {
    let cancelled = || ipc_state.is_some_and(|state| state.shutdown.requested());
    let engine_config = resolve_engine_config_with_validator(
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
        |device_mode| validate_device_request(device_mode, log),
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

/// Startup session and metadata shared with the simulation path.
pub(super) struct OpenedEngine {
    /// Settings reused after idle offload.
    pub(super) recipe: EngineRecipe,
    model_path: PathBuf,
    /// Warmed session transferred to the worker.
    pub(super) engine: Engine,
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
    let requested = start.requested_control_families();
    if !requested.is_empty() {
        validate_model_controls(&requested, &model_path)?;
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

#[cfg(test)]
mod tests;
