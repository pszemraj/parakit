//! Command-line interface definitions for the `parakit` binary.

use clap::{Args, Parser, Subcommand};
use parakit::inference::{DeviceMode, InferenceOptions};
use parakit::models::{
    resolve_model_selection, ModelArgs, ModelPreset, ModelQuantization, ModelSelection,
};
use parakit::rules::CleaningProfile;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use crate::config::ConfigFile;
#[cfg(target_os = "linux")]
use crate::daemon::hotkey::HotkeyBackend;
use crate::daemon::inject::PasteMode;

/// Parsed global options and the subcommand to run.
///
/// Running with no subcommand behaves exactly like `parakit start` with no
/// flags: it starts the push-to-talk daemon.
#[derive(Parser, Debug)]
#[command(
    name = "parakit",
    version = concat!(env!("CARGO_PKG_VERSION"), " (CLI binary)"),
    long_version = concat!(env!("CARGO_PKG_VERSION"), " (CLI binary)\nRun `parakit status` to compare with the running daemon."),
    about = "Local push-to-talk dictation. Run `parakit` to start.",
    long_about = "Local push-to-talk dictation. Hold the shortcut to record and release it to insert text.\n\nRun `parakit` to start. Missing preset models download automatically. Use `parakit start --help` for model and dictation options, or `parakit doctor` to check your setup."
)]
pub(crate) struct Cli {
    /// Subcommand to run. Defaults to starting the push-to-talk daemon (as
    /// if `start` had been given with no flags).
    #[command(subcommand)]
    pub(crate) command: Option<Commands>,

    /// Config file for start, doctor, rules and config.
    #[arg(long, global = true, value_name = "PATH")]
    pub(crate) config: Option<PathBuf>,

    /// Model cache for start, doctor, fetch and cache.
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) models_dir: Option<PathBuf>,

    /// Suppress stdout. Errors and warnings still go to stderr.
    #[arg(long, short = 'q', global = true, display_order = 100)]
    pub(crate) quiet: bool,

    /// Show extra diagnostics where available.
    #[arg(
        long,
        short = 'v',
        global = true,
        display_order = 100,
        conflicts_with = "quiet"
    )]
    pub(crate) verbose: bool,
}

impl Cli {
    /// Global flags can appear on either side of the subcommand.
    ///
    /// # Returns
    /// Success when the command accepts all supplied path options.
    ///
    /// # Errors
    /// Reject paths the selected command cannot use before contacting the daemon.
    pub(crate) fn check_path_overrides(&self) -> anyhow::Result<()> {
        let (uses_config, uses_models) = match &self.command {
            None | Some(Commands::Start(_) | Commands::Doctor(_)) => return Ok(()),
            Some(Commands::Config(_) | Commands::Rules(_)) => (true, false),
            Some(Commands::Cache(_) | Commands::Fetch(_)) => (false, true),
            Some(Commands::Restart) if self.config.is_some() || self.models_dir.is_some() => {
                anyhow::bail!(
                    "`parakit restart` reuses the original paths. To change --config or \
                     --models-dir, run `parakit stop`, then `parakit start` with the new options"
                );
            }
            _ => (false, false),
        };
        if self.config.is_some() && !uses_config {
            anyhow::bail!("--config only applies to start, doctor, rules and config");
        }
        if self.models_dir.is_some() && !uses_models {
            anyhow::bail!("--models-dir only applies to start, doctor, fetch and cache");
        }
        Ok(())
    }

    /// Return whether verbose diagnostics are enabled: not CLI `--quiet`,
    /// and either CLI `--verbose` OR config `daemon.verbose` (default false).
    ///
    /// `--quiet` and `--verbose` conflict at the CLI level
    /// (`conflicts_with`), but a config `verbose = true` cannot participate
    /// in that check. Folding `quiet` into this helper keeps native-library
    /// logging and application logging under the same quiet-mode contract.
    ///
    /// # Returns
    ///
    /// `true` when verbose diagnostics should print.
    pub(crate) fn effective_verbose(&self, config: &ConfigFile) -> bool {
        !self.quiet && (self.verbose || config.daemon.verbose())
    }
}

/// Top-level subcommands.
#[derive(Subcommand, Debug)]
pub(crate) enum Commands {
    /// Start dictation (default).
    ///
    /// Use --verbose for paths, backend details and timings, or --quiet for background use.
    Start(StartCli),
    /// Manage the Linux IBus input source.
    #[cfg(target_os = "linux")]
    Ibus(crate::ibus_command::IbusCli),
    /// List or test transcript cleaning rules.
    ///
    /// Both commands use the configured rules even when daemon cleaning is off.
    Rules(RulesCli),
    /// Download or prepare a model for offline use.
    ///
    /// With no arguments, fetch prepares Cohere Transcribe 2 Nano Q8_0.
    /// It ignores daemon settings and prints a start command without changing
    /// the running model.
    ///
    /// Rerun the same command to resume an interrupted download when possible.
    #[command(
        after_long_help = "Examples:\n  parakit fetch\n  parakit fetch --model-preset parakeet-ultra\n  parakit fetch --model-preset qwen3-asr-1.7b --quantize q6_k"
    )]
    Fetch(FetchCli),
    /// List cached models or locate the cache.
    Cache(CacheCli),
    /// Inspect, create or edit the config file.
    Config(ConfigCli),
    /// Check whether dictation can start.
    ///
    /// Checks the desktop, microphone and model prerequisites without loading
    /// a model. Exits 0 when ready or 1 when blocked.
    Doctor(DoctorCli),
    /// Show daemon status and versions.
    ///
    /// Use --verbose for the PID, active model, microphone and settings.
    /// Reports a stopped daemon and exits successfully.
    Status,
    /// Stop the daemon.
    ///
    /// Waits for shutdown. Succeeds if the daemon is already stopped.
    Stop,
    /// Restart the daemon to apply config changes.
    ///
    /// Reuses the original arguments, working directory and environment.
    /// To change --config or --models-dir, run `parakit stop` and then `parakit start`.
    /// Restart clears transcript history. Check readiness with `parakit status --verbose`.
    Restart,
    /// Copy a recent transcript to the clipboard.
    ///
    /// Run `parakit history --plain` to see the available transcript numbers.
    CopyLast(HistoryRefCli),
    /// Browse or list recent transcripts.
    ///
    /// In a terminal, use Up/Down to select, Enter to copy and Esc to cancel.
    /// Piping the output or passing --plain prints a newest-first list.
    History(HistoryCli),
    /// Test text insertion in the focused field.
    ///
    /// Sends text through the running daemon's configured insertion path without
    /// recording audio. This inserts real text, so use an empty field.
    TestPaste(TestPasteCli),
}

/// Desktop options shared by daemon startup and prerequisite checks.
#[derive(Args, Debug, Default, PartialEq)]
pub(crate) struct DesktopOptions {
    /// Choose how to paste or type text.
    ///
    /// Defaults to terminal paste on Linux and standard paste elsewhere.
    #[arg(long, value_enum)]
    paste_mode: Option<PasteMode>,

    /// Select the Linux insertion backend.
    ///
    /// Automatic selection follows the hotkey backend. IBus insertion requires IBus hotkeys.
    #[cfg(target_os = "linux")]
    #[arg(long, value_enum)]
    insertion_backend: Option<crate::daemon::desktop::linux_insertion::InsertionBackend>,

    /// Select the Linux hotkey backend.
    ///
    /// Overrides `hotkey.backend`. The default, `auto`, uses IBus on Wayland
    /// and registers Ctrl+Space on X11.
    #[cfg(target_os = "linux")]
    #[arg(long, value_enum)]
    hotkey_backend: Option<HotkeyBackend>,
}

impl DesktopOptions {
    /// Resolve the paste mode using CLI, config, then the platform default.
    ///
    /// # Returns
    /// The selected batch insertion style.
    pub(crate) fn effective_paste_mode(&self, config: &ConfigFile) -> PasteMode {
        self.paste_mode
            .unwrap_or_else(|| config.daemon.effective_paste_mode())
    }

    /// Resolve Linux insertion transport using CLI, config, then automatic selection.
    ///
    /// # Returns
    /// The selected transport preference.
    #[cfg(target_os = "linux")]
    pub(crate) fn effective_insertion_backend(
        &self,
        config: &ConfigFile,
    ) -> crate::daemon::desktop::linux_insertion::InsertionBackend {
        self.insertion_backend
            .unwrap_or_else(|| config.daemon.effective_insertion_backend())
    }

    /// Resolve the Linux hotkey backend using CLI, config, then automatic selection.
    ///
    /// # Returns
    /// The selected hotkey backend.
    #[cfg(target_os = "linux")]
    pub(crate) fn effective_hotkey_backend(&self, config: &ConfigFile) -> HotkeyBackend {
        self.hotkey_backend
            .unwrap_or_else(|| config.hotkey.effective_backend())
    }
}

/// Arguments for starting the push-to-talk daemon.
#[derive(Args, Debug, Default, PartialEq)]
#[command(mut_arg("model_preset", |arg| arg.visible_alias("preset")))]
pub(crate) struct StartCli {
    /// Shared model selection and inference options.
    #[command(flatten)]
    pub(crate) model_args: ModelArgs,

    /// Unload the model after N idle minutes (default 10). Zero keeps it loaded.
    #[arg(long, value_name = "N")]
    pub(crate) model_idle_minutes: Option<u64>,

    /// Desktop transport and hotkey options.
    #[command(flatten)]
    pub(crate) desktop: DesktopOptions,

    /// Leave the transcript on the clipboard after pasting.
    ///
    /// Overrides `daemon.keep_transcript_clipboard = false`. Conflicts with `--no-keep-transcript-clipboard`.
    #[arg(long, conflicts_with = "no_keep_transcript_clipboard")]
    pub(crate) keep_transcript_clipboard: bool,

    /// Restore the previous clipboard contents after pasting (default).
    ///
    /// Overrides `daemon.keep_transcript_clipboard = true`. Conflicts with `--keep-transcript-clipboard`.
    #[arg(long, conflicts_with = "keep_transcript_clipboard")]
    pub(crate) no_keep_transcript_clipboard: bool,

    /// Disable the start, success and error tones.
    ///
    /// Overrides `daemon.sounds = true`. Conflicts with `--sounds`.
    #[arg(long, conflicts_with = "sounds")]
    pub(crate) no_sounds: bool,

    /// Enable the start, success and error tones (default).
    ///
    /// Overrides `daemon.sounds = false`. Conflicts with `--no-sounds`.
    #[arg(long, conflicts_with = "no_sounds")]
    pub(crate) sounds: bool,

    /// Disable Parakit's text cleaning. Cohere's native transcript mode still applies.
    ///
    /// Overrides `cleaning.enabled = true`. Conflicts with `--cleaning`.
    #[arg(long, conflicts_with = "cleaning")]
    pub(crate) no_cleaning: bool,

    /// Enable Parakit's text cleaning (default).
    ///
    /// Overrides `cleaning.enabled = false`. Conflicts with `--no-cleaning`.
    #[arg(long, conflicts_with = "no_cleaning")]
    pub(crate) cleaning: bool,

    /// Select safe (default) or aggressive cleanup. This does not enable cleaning.
    ///
    /// Overrides `cleaning.profile`. Aggressive cleanup can remove meaningful
    /// words such as `like` in comparisons.
    #[arg(long, value_name = "PROFILE", value_parser = <CleaningProfile as std::str::FromStr>::from_str)]
    pub(crate) cleaning_profile: Option<CleaningProfile>,

    /// Cleaning overrides shared with the `rules` subcommands.
    #[command(flatten)]
    pub(crate) cleaning_overrides: CleaningOverrides,

    /// Directory for JSONL transcription logs. One file is written per local day.
    #[arg(long, value_name = "DIR")]
    pub(crate) log_dir: Option<PathBuf>,

    /// Hidden validation path: send a WAV through the daemon PTT worker without insertion.
    #[arg(long, hide = true, value_name = "WAV")]
    pub(crate) simulate_ptt_audio: Vec<PathBuf>,

    /// Repeat the hidden WAV validation flow in one worker process.
    #[arg(long, hide = true, requires = "simulate_ptt_audio", value_name = "N")]
    pub(crate) simulate_ptt_repeat: Option<NonZeroUsize>,

    /// Wait between simulated dictations and verify the expected residency.
    #[arg(
        long,
        hide = true,
        requires = "simulate_ptt_audio",
        value_name = "SECONDS"
    )]
    pub(crate) simulate_ptt_idle_seconds: Option<u64>,
}

impl StartCli {
    /// Return whether this invocation supplies settings for a new daemon.
    ///
    /// # Returns
    /// `true` when an already-running daemon would ignore supplied options.
    pub(crate) fn has_runtime_overrides(&self) -> bool {
        self != &Self::default()
    }

    /// Resolve preset precision; this value is unused for an explicit model file.
    ///
    /// # Returns
    /// CLI precision, configured precision, or Q8_0.
    pub(crate) fn effective_quantization(&self, config: &ConfigFile) -> ModelQuantization {
        self.model_args
            .quantize
            .or(config.daemon.quantize)
            .unwrap_or_default()
    }

    /// Effective idle timeout in whole minutes; CLI overrides config and default.
    ///
    /// # Returns
    ///
    /// The selected minutes, including zero when offload is disabled.
    pub(crate) fn effective_model_idle_minutes(&self, config: &ConfigFile) -> u64 {
        self.model_idle_minutes
            .unwrap_or_else(|| config.daemon.effective_model_idle_minutes())
    }
    /// Resolve the CLI model choice before the configured choice and default.
    ///
    /// # Returns
    /// The selected local path or hosted preset.
    ///
    /// # Errors
    /// Returns an error when a source sets both a path and a preset.
    pub(crate) fn effective_model_selection(
        &self,
        config: &ConfigFile,
    ) -> anyhow::Result<ModelSelection> {
        resolve_model_selection(
            self.model_args.model.as_deref(),
            self.model_args.model_preset,
            config.daemon.model.as_deref(),
            config.daemon.model_preset,
        )
    }

    /// Resolve the model and check that it can use the supplied CLI options.
    ///
    /// # Returns
    ///
    /// The selected local model path or hosted preset.
    ///
    /// # Errors
    ///
    /// Reports conflicting model paths, presets or precision options.
    pub(crate) fn checked_model_selection(
        &self,
        config: &ConfigFile,
    ) -> anyhow::Result<ModelSelection> {
        let selection = self.effective_model_selection(config)?;
        if matches!(selection, ModelSelection::Local(_)) && self.model_args.quantize.is_some() {
            anyhow::bail!(
                "--quantize selects a preset's precision; use --model-preset to override daemon.model"
            );
        }
        Ok(selection)
    }

    /// # Returns
    /// Inference controls with explicit command-line values taking precedence.
    pub(crate) fn effective_inference_options(&self, config: &ConfigFile) -> InferenceOptions {
        self.model_args
            .inference_options(config.inference_options())
    }

    /// Return the selected compute device: CLI `--device`, then config
    /// `daemon.device`, then [`DeviceMode::default`] (`auto`).
    ///
    /// # Returns
    ///
    /// The effective device mode.
    pub(crate) fn effective_device(&self, config: &ConfigFile) -> DeviceMode {
        self.model_args
            .device
            .unwrap_or_else(|| config.daemon.effective_device())
    }

    /// Return the selected CPU thread count override: CLI `--threads`, then
    /// config `daemon.threads`. `None` means "use the detected default".
    ///
    /// # Returns
    ///
    /// The effective thread count override, if any.
    pub(crate) fn effective_threads(&self, config: &ConfigFile) -> Option<NonZeroUsize> {
        self.model_args.threads.or(config.daemon.threads)
    }

    /// Return the selected transcription log directory: CLI `--log-dir`,
    /// then config `logging.dir`. `None` means transcription logging is
    /// disabled.
    ///
    /// # Returns
    ///
    /// The effective log directory, if any.
    pub(crate) fn effective_log_dir(&self, config: &ConfigFile) -> Option<PathBuf> {
        self.log_dir.clone().or_else(|| config.logging.dir.clone())
    }

    /// Return whether audio cues are enabled: explicit `--sounds` forces
    /// `true`, explicit `--no-sounds` forces `false`; with neither flag, falls
    /// back to config `daemon.sounds` (default enabled). The two flags
    /// conflict with each other, so at most one applies per invocation.
    ///
    /// # Returns
    ///
    /// `true` when start/success/error tones should play.
    pub(crate) fn effective_sounds_enabled(&self, config: &ConfigFile) -> bool {
        resolve_bool_override(self.sounds, self.no_sounds, config.daemon.sounds_enabled())
    }

    /// Return whether the text-cleaning pipeline is enabled: explicit
    /// `--cleaning` forces `true`, explicit `--no-cleaning` forces `false`;
    /// with neither flag, falls back to config `cleaning.enabled` (default
    /// enabled). The two flags conflict with each other, so at most one
    /// applies per invocation.
    ///
    /// # Returns
    ///
    /// `true` when the cleaning pipeline should run.
    pub(crate) fn effective_cleaning_enabled(&self, config: &ConfigFile) -> bool {
        resolve_bool_override(self.cleaning, self.no_cleaning, config.cleaning.enabled())
    }

    /// Return the cleanup behavior tier: CLI `--cleaning-profile`, then config
    /// `cleaning.profile`, then [`CleaningProfile::Safe`].
    ///
    /// The safe default is deliberate. Broad semantic editing, in particular
    /// deleting discourse markers such as `like`, `you know`, and `I mean`,
    /// only happens when the caller opts in to `aggressive`.
    ///
    /// # Arguments
    ///
    /// * `config` - Loaded configuration file values.
    ///
    /// # Returns
    ///
    /// The profile the cleaner should be built with.
    pub(crate) fn effective_cleaning_profile(&self, config: &ConfigFile) -> CleaningProfile {
        self.cleaning_profile
            .unwrap_or_else(|| config.cleaning.effective_profile())
    }

    /// Return whether the transcript should stay on the clipboard after
    /// paste: explicit `--keep-transcript-clipboard` forces `true`, explicit
    /// `--no-keep-transcript-clipboard` forces `false`; with neither flag,
    /// falls back to config `daemon.keep_transcript_clipboard` (default
    /// false). The two flags conflict with each other, so at most one applies
    /// per invocation.
    ///
    /// # Returns
    ///
    /// `true` when the previous clipboard contents should not be restored.
    pub(crate) fn effective_keep_transcript_clipboard(&self, config: &ConfigFile) -> bool {
        resolve_bool_override(
            self.keep_transcript_clipboard,
            self.no_keep_transcript_clipboard,
            config.daemon.keep_transcript_clipboard(),
        )
    }
}

/// Arguments for `copy-last`.
#[derive(Args, Debug)]
pub(crate) struct HistoryRefCli {
    /// Transcript number. Defaults to 1, the newest entry.
    pub(crate) index: Option<usize>,
}

/// Arguments for browsing or printing remembered transcripts.
#[derive(Args, Debug)]
pub(crate) struct HistoryCli {
    /// Show at most N entries, newest first (N must be at least 1).
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
    /// Print the list even in an interactive terminal.
    #[arg(long, conflicts_with = "text")]
    pub(crate) plain: bool,
    /// Print one full transcript. The newest is 1.
    ///
    /// Leaves the clipboard unchanged. Conflicts with --plain and --limit.
    #[arg(long, value_name = "N", conflicts_with = "limit")]
    pub(crate) text: Option<NonZeroUsize>,
}

/// Arguments for model cache inspection commands.
#[derive(Args, Debug)]
pub(crate) struct CacheCli {
    /// Cache subcommand. Defaults to `list`.
    #[command(subcommand)]
    pub(crate) command: Option<CacheCommand>,
}

/// Model cache inspection actions.
#[derive(Subcommand, Debug)]
pub(crate) enum CacheCommand {
    /// List model paths, precision and file sizes (default).
    List,
    /// Print the model cache directory.
    Dir,
}

/// Arguments for config file inspection and editing commands.
#[derive(Args, Debug)]
pub(crate) struct ConfigCli {
    /// Config subcommand. Defaults to `show`.
    #[command(subcommand)]
    pub(crate) command: Option<ConfigCommand>,
}

/// Config file actions.
#[derive(Subcommand, Debug)]
pub(crate) enum ConfigCommand {
    /// Print the config path without reading the file.
    ///
    /// Use `parakit config init` to create the file there.
    Path,
    /// Create a commented config template.
    Init {
        /// Replace an existing config file with the template.
        #[arg(long)]
        force: bool,
    },
    /// Validate the file and show resolved settings (default).
    ///
    /// Includes built-in defaults. Use `parakit status --verbose` to inspect
    /// the running daemon. Use --quiet to show only warnings and errors.
    Show,
    /// Open the config file in your editor.
    ///
    /// Creates a missing file from the template. Uses $VISUAL, then $EDITOR.
    /// Run `parakit restart` to apply changes to a running daemon.
    Edit,
}

/// Arguments controlling model acquisition for `parakit fetch`.
#[derive(Args, Debug)]
pub(crate) struct FetchCli {
    /// Select a preset (default: cohere-transcribe-2-nano).
    #[arg(long, value_enum, conflicts_with_all = ["source", "file", "sha256"])]
    pub(crate) model_preset: Option<ModelPreset>,

    /// Select preset precision (default: q8_0).
    ///
    /// Cohere downloads Q6_K directly. Other presets use crispasr-quantize to
    /// prepare missing Q6_K files. Cannot be combined with --from-source.
    #[arg(
        long,
        value_enum,
        conflicts_with_all = ["from_source", "source", "file", "sha256"]
    )]
    pub(crate) quantize: Option<ModelQuantization>,
    /// Hugging Face owner/repo[@revision] or a direct GGUF URL.
    ///
    /// Use an HTTP or HTTPS URL to a .gguf file. Omit this argument to use a preset.
    #[arg(value_name = "REPO_OR_URL", conflicts_with = "from_source")]
    pub(crate) source: Option<String>,

    /// Select a .gguf file in a Hugging Face repository.
    ///
    /// Requires a repository name. Omit this option for a direct URL.
    #[arg(
        help_heading = "Custom downloads",
        long,
        value_name = "NAME",
        requires = "source",
        conflicts_with = "from_source"
    )]
    pub(crate) file: Option<String>,

    /// Verify a repository or URL download against a SHA-256 digest (64 hex digits).
    ///
    /// Files are hashed only when this option is supplied. Required for HTTP/1
    /// downloads without a content length or chunked transfer encoding.
    #[arg(
        help_heading = "Custom downloads",
        long,
        value_name = "HEX",
        requires = "source",
        conflicts_with = "from_source",
        value_parser = parse_sha256_arg
    )]
    pub(crate) sha256: Option<String>,

    /// Download or rebuild even if the model is cached.
    ///
    /// Discards partial downloads instead of resuming them.
    #[arg(long)]
    pub(crate) force: bool,

    /// Convert a preset's original checkpoint to F16, then quantize to Q8_0.
    #[arg(long, help_heading = "Source rebuilds", conflicts_with_all = ["source", "file", "sha256"])]
    pub(crate) from_source: bool,

    /// Use a local Qwen, Cohere or Moondream checkpoint with --from-source.
    #[arg(
        long,
        help_heading = "Source rebuilds",
        value_name = "PATH",
        requires = "from_source"
    )]
    pub(crate) checkpoint_dir: Option<PathBuf>,

    /// Keep the parakeet-v3 .nemo checkpoint after --from-source.
    #[arg(long, help_heading = "Source rebuilds", requires = "from_source")]
    pub(crate) keep_nemo: bool,

    /// Keep the intermediate F16 GGUF after --from-source.
    #[arg(long, help_heading = "Source rebuilds", requires = "from_source")]
    pub(crate) keep_f16: bool,
}

/// Validate a `--sha256` CLI value: exactly 64 hexadecimal characters.
///
/// # Returns
///
/// The digest normalized to lowercase.
///
/// # Errors
///
/// Returns a message when `value` is not 64 hex characters.
fn parse_sha256_arg(value: &str) -> Result<String, String> {
    if parakit::checksum::is_sha256_hex(value) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(format!(
            "expected 64 hexadecimal characters (a SHA256 digest), got {} characters",
            value.len()
        ))
    }
}

/// Arguments for runtime prerequisite checks.
#[derive(Args, Debug)]
pub(crate) struct DoctorCli {
    /// Desktop options to check without changing a running or future daemon.
    #[command(flatten)]
    pub(crate) desktop: DesktopOptions,
    /// Test insertion where supported. A temporary window may take focus.
    ///
    /// X11 checks the paste shortcut. Windows and macOS read back inserted text.
    /// IBus checks connection and registration only. Direct typing skips the
    /// window test outside macOS.
    #[arg(long)]
    pub(crate) deep: bool,
}

/// Arguments for testing the daemon paste path.
#[derive(Args, Debug)]
pub(crate) struct TestPasteCli {
    /// Text to insert. Quote phrases containing spaces.
    pub(crate) text: String,
}

/// Arguments for inspecting and testing the transcript cleaning rules.
#[derive(Args, Debug)]
pub(crate) struct RulesCli {
    /// Rules subcommand. Defaults to `list`.
    #[command(subcommand)]
    pub(crate) command: Option<RulesCommand>,
}

/// Cleaning-rule inspection and testing actions.
#[derive(Subcommand, Debug)]
pub(crate) enum RulesCommand {
    /// List rules and show which are enabled (default).
    List(RulesArgs),
    /// Preview cleaning and show which rules changed the text.
    Test {
        /// Text to clean. Quote phrases containing spaces.
        #[arg(value_name = "TEXT")]
        input: String,
        #[command(flatten)]
        args: RulesArgs,
    },
}

/// Options shared by `rules list` and `rules test`, resolved the same way as
/// their `start` counterparts (see [`crate::config::CleaningConfig`] and
/// [`CleaningOverrides`]).
///
/// No `--cleaning`/`--no-cleaning` here: testing or listing rules with
/// cleaning off is meaningless.
#[derive(Args, Debug, Default)]
pub(crate) struct RulesArgs {
    /// Select safe (default) or aggressive cleanup.
    ///
    /// Overrides `cleaning.profile`. Aggressive cleanup can remove meaningful
    /// words such as `like` in comparisons.
    #[arg(long, value_name = "PROFILE", value_parser = <CleaningProfile as std::str::FromStr>::from_str)]
    pub(crate) profile: Option<CleaningProfile>,

    /// Cleaning overrides shared with `start`.
    #[command(flatten)]
    pub(crate) cleaning_overrides: CleaningOverrides,
}

/// Common rule-disable and terminal-period flags for `start` and `rules`.
#[derive(Args, Debug, Default, PartialEq)]
pub(crate) struct CleaningOverrides {
    /// Keep a single trailing period.
    ///
    /// Overrides `cleaning.keep_trailing_period = false`. Conflicts with `--no-keep-trailing-period`.
    #[arg(long, conflicts_with = "no_keep_trailing_period")]
    pub(crate) keep_trailing_period: bool,

    /// Drop a single trailing period (default).
    ///
    /// Overrides `cleaning.keep_trailing_period = true`. Conflicts with `--keep-trailing-period`.
    #[arg(long, conflicts_with = "keep_trailing_period")]
    pub(crate) no_keep_trailing_period: bool,

    /// Disable a rule by name. Repeat for multiple rules.
    ///
    /// Use `parakit rules list` to find rule names.
    #[arg(long, value_name = "NAME")]
    pub(crate) disable_rule: Vec<String>,
}

impl RulesArgs {
    /// Return the cleanup behavior tier: CLI `--profile`, then config
    /// `cleaning.profile`, then [`CleaningProfile::Safe`]. See
    /// [`StartCli::effective_cleaning_profile`] for the shared precedence.
    ///
    /// # Returns
    ///
    /// The profile the cleaner should be built with.
    pub(crate) fn effective_cleaning_profile(&self, config: &ConfigFile) -> CleaningProfile {
        self.profile
            .unwrap_or_else(|| config.cleaning.effective_profile())
    }
}

impl CleaningOverrides {
    /// Resolve terminal-period cleanup: an explicit keep/drop flag wins,
    /// otherwise use the inverse of `cleaning.keep_trailing_period`.
    /// The default drops the period for messaging-style dictation.
    ///
    /// # Returns
    ///
    /// `true` when the terminal-period pass should be enabled.
    pub(crate) fn effective_drops_trailing_period(&self, config: &ConfigFile) -> bool {
        resolve_bool_override(
            self.no_keep_trailing_period,
            self.keep_trailing_period,
            !config.cleaning.keep_trailing_period(),
        )
    }

    /// Return the union of CLI `--disable-rule` names and config
    /// `cleaning.disabled_rules`, without duplicates.
    ///
    /// # Returns
    ///
    /// The merged list of rule names to disable.
    pub(crate) fn effective_disabled_rules(&self, config: &ConfigFile) -> Vec<String> {
        config.cleaning.merged_disabled_rules(&self.disable_rule)
    }
}

/// Resolve one mutually exclusive positive/negative CLI flag pair.
///
/// # Arguments
///
/// * `force_true` - Explicit flag that enables the behavior.
/// * `force_false` - Explicit flag that disables the behavior.
/// * `fallback` - Config/default value when neither flag is present.
///
/// # Returns
///
/// The explicit override when present, otherwise `fallback`.
const fn resolve_bool_override(force_true: bool, force_false: bool, fallback: bool) -> bool {
    if force_true {
        true
    } else if force_false {
        false
    } else {
        fallback
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
