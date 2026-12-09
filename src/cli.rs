//! Command-line interface definitions for the `parakit` binary.

use clap::{Args, Parser, Subcommand};
use parakit::cohere::{normalize_cohere_language, TranscriptMode};
use parakit::inference::{DeviceMode, InferenceOptions};
use parakit::model::{
    resolve_model_selection, BackendFamily, ModelPreset, ModelQuantization, ModelSelection,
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
    about = "Push-to-talk dictation daemon backed by CrispASR.",
    long_about = "Local push-to-talk dictation. Hold the hotkey to record, then release to insert the transcript.\n\nRun `parakit` to start. The default model downloads automatically on first use. Run `parakit doctor` if setup is blocked, and `parakit stop` to stop a running instance. Use --verbose for diagnostics or --quiet for background use."
)]
pub(crate) struct Cli {
    /// Subcommand to run. Defaults to starting the push-to-talk daemon (as
    /// if `start` had been given with no flags).
    #[command(subcommand)]
    pub(crate) command: Option<Commands>,

    /// Quiet mode: suppress stdout. Errors and warnings still go to stderr.
    /// Suitable for backgrounding the daemon.
    #[arg(long, short = 'q', global = true)]
    pub(crate) quiet: bool,

    /// Verbose diagnostics: paths, backend details, and timing lines.
    #[arg(long, short = 'v', global = true, conflicts_with = "quiet")]
    pub(crate) verbose: bool,
}

impl Cli {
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
    /// Start the push-to-talk daemon (default when no subcommand is given).
    Start(StartCli),
    /// Install or inspect the Linux input-method integration.
    #[cfg(target_os = "linux")]
    Ibus(crate::ibus_command::IbusCli),
    /// Inspect and test the transcript cleaning rules.
    Rules(RulesCli),
    /// Acquire a GGUF model: a hosted Q8_0 preset, a Hugging Face repo, or a direct URL.
    #[command(
        long_about = "Download a model without starting dictation.\n\nWith no arguments, downloads the default Parakeet Ultra Q8_0 model. Use --model-preset to select another model. With --quantize q6_k, Cohere presets download Q6_K directly and other presets prepare it locally. Run the same command again to resume an interrupted download.\n\nExamples:\n  parakit fetch\n  parakit fetch --model-preset qwen3-asr-1.7b --quantize q6_k\n  parakit fetch --model-preset cohere-transcribe-2-nano --quantize q6_k\n\nFetching does not change the running model. The command prints how to start with the downloaded model. Normal startup downloads missing models automatically, so a separate fetch is optional.\n\nAdvanced: pass a Hugging Face repo or direct GGUF URL as the source, or use --from-source to convert the original checkpoint locally."
    )]
    Fetch(FetchCli),
    /// Inspect the parakit model cache.
    Cache(CacheCli),
    /// Inspect or edit the parakit config file.
    Config(ConfigCli),
    /// Check runtime prerequisites without starting. Exits 0 when ready, 1 when blocked.
    Doctor(DoctorCli),
    /// Query a running daemon over the local control socket.
    Status,
    /// Stop a running daemon over the local control socket.
    Stop,
    /// Relaunch the running daemon with its original arguments.
    Restart,
    /// Copy a transcript remembered by the running daemon.
    CopyLast(HistoryRefCli),
    /// Browse remembered transcripts in a terminal, or print their listing in a pipe.
    History(HistoryCli),
    /// Exercise clipboard staging and paste without recording microphone audio.
    TestPaste(TestPasteCli),
}

/// Desktop options shared by daemon startup and prerequisite checks.
#[derive(Args, Debug, Default, PartialEq)]
pub(crate) struct DesktopOptions {
    /// Batch insertion style. Defaults to terminal paste on Linux and standard paste elsewhere.
    #[arg(long, value_enum)]
    paste_mode: Option<PasteMode>,

    /// Linux insertion transport: follow the hotkey backend, require IBus PTT, or use X11.
    #[cfg(target_os = "linux")]
    #[arg(long, value_enum)]
    insertion_backend: Option<crate::daemon::desktop::linux_insertion::InsertionBackend>,

    /// Linux hotkey backend. `auto` uses IBus on Wayland and registers Ctrl+Space on X11.
    /// Defaults to `config.toml`'s `hotkey.backend`, then `auto`.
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
pub(crate) struct StartCli {
    /// Path to a GGUF model file. Overrides the cached Q8_0 model.
    #[arg(
        short = 'm',
        long,
        value_name = "PATH",
        conflicts_with = "model_preset"
    )]
    pub(crate) model: Option<PathBuf>,

    /// Select a model preset. Defaults to parakeet-ultra; Qwen is experimental and Redux is for testing only.
    #[arg(long, value_enum)]
    pub(crate) model_preset: Option<ModelPreset>,

    /// Preset precision: q8_0 (default) or q6_k. Cohere downloads Q6_K directly; other presets use crispasr-quantize.
    #[arg(long, value_enum, conflicts_with = "model")]
    pub(crate) quantize: Option<ModelQuantization>,

    /// Qwen source language code or name; auto detects the language (default).
    #[arg(long, value_name = "LANGUAGE", value_parser = parse_qwen_language)]
    pub(crate) qwen_language: Option<String>,

    /// Qwen generation budget per native chunk (1 to 4096; default 512).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=4096))]
    pub(crate) qwen_max_new_tokens: Option<u32>,

    /// Cohere source language code, or auto to detect the language (default).
    #[arg(long, value_name = "LANGUAGE", value_parser = parse_cohere_language)]
    pub(crate) cohere_language: Option<String>,

    /// Cohere's native transcript style (default: clean), independent of Parakit's cleaning rules.
    #[arg(long, value_enum)]
    pub(crate) cohere_transcript_mode: Option<TranscriptMode>,

    /// CPU inference threads. Defaults to half the logical CPUs, at least 2 (1 on a single-CPU machine).
    #[arg(long, value_name = "N", value_parser = parse_thread_count)]
    pub(crate) threads: Option<NonZeroUsize>,

    /// Unload the model after N idle minutes (default 10). Zero keeps it loaded.
    #[arg(long, value_name = "N")]
    pub(crate) model_idle_minutes: Option<u64>,

    /// Runtime compute device. `auto` uses the best GPU when available and CPU otherwise.
    /// Defaults to `config.toml`'s `daemon.device`, then `auto`.
    #[arg(long, value_enum)]
    pub(crate) device: Option<DeviceMode>,

    /// Desktop transport and hotkey options.
    #[command(flatten)]
    pub(crate) desktop: DesktopOptions,

    /// Leave dictated text on the clipboard after paste instead of restoring
    /// previous clipboard contents. Overrides a configured
    /// `daemon.keep_transcript_clipboard = false`; conflicts with
    /// `--no-keep-transcript-clipboard`.
    #[arg(long, conflicts_with = "no_keep_transcript_clipboard")]
    pub(crate) keep_transcript_clipboard: bool,

    /// Restore the previous clipboard contents after paste instead of leaving
    /// the transcript. Overrides a configured
    /// `daemon.keep_transcript_clipboard = true`; conflicts with
    /// `--keep-transcript-clipboard`.
    #[arg(long, conflicts_with = "keep_transcript_clipboard")]
    pub(crate) no_keep_transcript_clipboard: bool,

    /// Disable the audio cues (start / success / error tones). Overrides a
    /// configured `daemon.sounds = true`; conflicts with `--sounds`.
    #[arg(long, conflicts_with = "sounds")]
    pub(crate) no_sounds: bool,

    /// Enable the audio cues (start / success / error tones). Overrides a
    /// configured `daemon.sounds = false`; conflicts with `--no-sounds`.
    #[arg(long, conflicts_with = "no_sounds")]
    pub(crate) sounds: bool,

    /// Disable Parakit's text cleaning rules. Cohere's native transcript mode still applies.
    /// Overrides a configured `cleaning.enabled = true`; conflicts with
    /// `--cleaning`.
    #[arg(long, conflicts_with = "cleaning")]
    pub(crate) no_cleaning: bool,

    /// Enable Parakit's text cleaning, which defaults to off for Cohere.
    /// Overrides a configured `cleaning.enabled = false`; conflicts with `--no-cleaning`.
    #[arg(long, conflicts_with = "no_cleaning")]
    pub(crate) cleaning: bool,

    /// Cleanup behavior tier. `safe` keeps semantic discourse markers such as
    /// comparative `like`; `aggressive` also deletes them. Defaults to
    /// `config.toml`'s `cleaning.profile`, then `safe`. This does not enable cleaning.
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
        self.quantize.or(config.daemon.quantize).unwrap_or_default()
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
            self.model.as_deref(),
            self.model_preset,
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
    /// Reports conflicting model options or a preset incompatible with explicit backend controls.
    pub(crate) fn checked_model_selection(
        &self,
        config: &ConfigFile,
    ) -> anyhow::Result<ModelSelection> {
        let selection = self.effective_model_selection(config)?;
        if matches!(selection, ModelSelection::Local(_)) && self.quantize.is_some() {
            anyhow::bail!(
                "--quantize selects a preset's precision; use --model-preset to override daemon.model"
            );
        }
        if let ModelSelection::Preset(preset) = &selection {
            self.check_backend_controls(Some(preset.backend()), None)?;
        }
        Ok(selection)
    }

    /// Resolve and validate inference controls before model acquisition.
    ///
    /// # Returns
    /// The effective inference options.
    ///
    /// # Errors
    /// Returns an error for an unsupported language or token budget.
    pub(crate) fn effective_inference_options(
        &self,
        config: &ConfigFile,
    ) -> anyhow::Result<InferenceOptions> {
        let mut options = config.inference_options();
        if let Some(language) = &self.qwen_language {
            options.qwen.language = Some(language.clone());
        }
        if let Some(max_new_tokens) = self.qwen_max_new_tokens {
            options.qwen.max_new_tokens = max_new_tokens as usize;
        }
        if let Some(language) = &self.cohere_language {
            options.cohere.language = Some(language.clone());
        }
        if let Some(mode) = self.cohere_transcript_mode {
            options.cohere.transcript_mode = mode;
        }
        options.qwen.validate().map_err(anyhow::Error::msg)?;
        options.cohere.validate().map_err(anyhow::Error::msg)?;
        Ok(options)
    }

    /// Whether this invocation explicitly requests model-specific controls.
    ///
    /// # Returns
    /// True when any Qwen or Cohere flag was supplied.
    pub(crate) fn has_backend_controls(&self) -> bool {
        self.has_qwen_controls() || self.has_cohere_controls()
    }

    fn has_qwen_controls(&self) -> bool {
        self.qwen_language.is_some() || self.qwen_max_new_tokens.is_some()
    }

    fn has_cohere_controls(&self) -> bool {
        self.cohere_language.is_some() || self.cohere_transcript_mode.is_some()
    }

    /// Check explicit model-specific flags against a preset or detected GGUF.
    ///
    /// # Arguments
    /// * `backend` - Recognized backend family, if any.
    /// * `detected` - Raw backend label to report for a GGUF mismatch.
    ///
    /// # Returns
    /// Success when all supplied flags apply to the model.
    ///
    /// # Errors
    /// Reports an explicitly supplied flag that belongs to another backend.
    pub(crate) fn check_backend_controls(
        &self,
        backend: Option<BackendFamily>,
        detected: Option<&str>,
    ) -> anyhow::Result<()> {
        let error = if self.has_qwen_controls() && backend != Some(BackendFamily::Qwen3) {
            "Qwen controls require a Qwen3-ASR model"
        } else if self.has_cohere_controls() && backend != Some(BackendFamily::CohereV2) {
            "Cohere controls require a Cohere Transcribe 2 model"
        } else {
            return Ok(());
        };
        match detected {
            Some(backend) => anyhow::bail!("{error} (detected {backend})"),
            None => anyhow::bail!("{error}"),
        }
    }

    /// Return the selected compute device: CLI `--device`, then config
    /// `daemon.device`, then [`DeviceMode::default`] (`auto`).
    ///
    /// # Returns
    ///
    /// The effective device mode.
    pub(crate) fn effective_device(&self, config: &ConfigFile) -> DeviceMode {
        self.device
            .unwrap_or_else(|| config.daemon.effective_device())
    }

    /// Return the selected CPU thread count override: CLI `--threads`, then
    /// config `daemon.threads`. `None` means "use the detected default".
    ///
    /// # Returns
    ///
    /// The effective thread count override, if any.
    pub(crate) fn effective_threads(&self, config: &ConfigFile) -> Option<NonZeroUsize> {
        self.threads.or(config.daemon.threads)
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
    /// with neither flag, falls back to config `cleaning.enabled` or the
    /// backend default.
    ///
    /// # Arguments
    /// * `config` - Loaded configuration file values.
    /// * `backend` - The selected or detected family, if known.
    ///
    /// # Returns
    ///
    /// `true` when the cleaning pipeline should run.
    pub(crate) fn effective_cleaning_enabled(
        &self,
        config: &ConfigFile,
        backend: Option<BackendFamily>,
    ) -> bool {
        resolve_bool_override(
            self.cleaning,
            self.no_cleaning,
            config.cleaning.enabled_for(backend),
        )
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
    /// Which remembered transcript to use, counting back from the most
    /// recent. 1 is the latest.
    pub(crate) index: Option<usize>,
}

/// Arguments for browsing or printing remembered transcripts.
#[derive(Args, Debug)]
pub(crate) struct HistoryCli {
    /// Show at most this many entries.
    #[arg(long)]
    pub(crate) limit: Option<usize>,
    /// Print the history listing instead of opening the terminal picker.
    #[arg(long, conflicts_with = "text")]
    pub(crate) plain: bool,
    /// Print the full text of transcript N, counting from the latest as 1.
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
    /// List cached model artifacts.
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
    /// Print the resolved config file path.
    Path,
    /// Write a commented template config file.
    Init {
        /// Overwrite an existing config file.
        #[arg(long)]
        force: bool,
    },
    /// Print the resolved config path and effective merged values.
    Show,
    /// Open the config file in $VISUAL or $EDITOR, creating it from the
    /// template first if it does not exist yet.
    Edit,
}

/// Arguments controlling model acquisition for `parakit fetch`.
#[derive(Args, Debug)]
pub(crate) struct FetchCli {
    /// Select a model's hosted Q8_0 artifact, or rebuild it with --from-source.
    #[arg(long, value_enum, conflicts_with_all = ["source", "file", "sha256"])]
    pub(crate) model_preset: Option<ModelPreset>,

    /// Preset precision: q8_0 (default) or q6_k. Cohere downloads Q6_K directly; other presets use crispasr-quantize.
    #[arg(
        long,
        value_enum,
        conflicts_with_all = ["from_source", "source", "file", "sha256"]
    )]
    pub(crate) quantize: Option<ModelQuantization>,
    /// Model source: a Hugging Face repo (`owner/repo` or
    /// `owner/repo@revision`) or a direct `http://`/`https://` URL to a
    /// `.gguf` file. Omit to fetch the default hosted Q8_0 GGUF.
    #[arg(value_name = "REPO_OR_URL", conflicts_with = "from_source")]
    pub(crate) source: Option<String>,

    /// Select a specific `.gguf` file inside a Hugging Face repo `source`.
    /// Requires `source`; rejected at run time when `source` is a URL.
    #[arg(
        long,
        value_name = "NAME",
        requires = "source",
        conflicts_with = "from_source"
    )]
    pub(crate) file: Option<String>,

    /// Expected SHA256 of the fetched file (64 hex characters). Files are
    /// hashed only when this option is supplied.
    #[arg(
        long,
        value_name = "HEX",
        requires = "source",
        conflicts_with = "from_source",
        value_parser = parse_sha256_arg
    )]
    pub(crate) sha256: Option<String>,

    /// Ignore cached artifacts and download or rebuild again.
    #[arg(long)]
    pub(crate) force: bool,

    /// Convert the selected model's original checkpoint to F16, then quantize to Q8_0.
    #[arg(long, conflicts_with_all = ["source", "file", "sha256"])]
    pub(crate) from_source: bool,

    /// Use a local Hugging Face checkpoint directory for a Qwen, Cohere, or Moondream rebuild.
    #[arg(long, value_name = "PATH", requires = "from_source")]
    pub(crate) checkpoint_dir: Option<PathBuf>,

    /// Keep the downloaded .nemo checkpoint after a parakeet-v3 source rebuild.
    #[arg(long, requires = "from_source")]
    pub(crate) keep_nemo: bool,

    /// Keep the intermediate F16 GGUF after source rebuild.
    #[arg(long, requires = "from_source")]
    pub(crate) keep_f16: bool,
}

/// Normalize a Qwen CLI language to its canonical model name.
///
/// # Errors
/// Returns a message for an unsupported language.
fn parse_qwen_language(value: &str) -> Result<String, String> {
    parakit::qwen::normalize_qwen_language(value)
        .map(|language| language.unwrap_or_else(|| "auto".to_owned()))
        .map_err(|error| error.to_string())
}

/// Normalize a Cohere CLI language to an ISO code or `auto`.
///
/// # Errors
/// Returns the supported language codes for an invalid value.
fn parse_cohere_language(value: &str) -> Result<String, String> {
    normalize_cohere_language(value).map(|language| language.unwrap_or_else(|| "auto".to_owned()))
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

/// Parse `--threads` with the same bounds config load applies to `daemon.threads`.
///
/// # Arguments
///
/// * `value` - Raw flag value.
///
/// # Returns
///
/// The thread count.
///
/// # Errors
///
/// Returns a message when `value` is not a positive integer or exceeds [`parakit::inference::MAX_THREADS`].
fn parse_thread_count(value: &str) -> Result<NonZeroUsize, String> {
    let threads: NonZeroUsize = value.parse().map_err(|err| format!("{err}"))?;
    if threads.get() > parakit::inference::MAX_THREADS {
        return Err(format!(
            "must be at most {}",
            parakit::inference::MAX_THREADS
        ));
    }
    Ok(threads)
}

/// Arguments for runtime prerequisite checks.
#[derive(Args, Debug)]
pub(crate) struct DoctorCli {
    /// Desktop options to check without changing a running or future daemon.
    #[command(flatten)]
    pub(crate) desktop: DesktopOptions,
    /// Run active smoke tests in addition to passive preflight checks.
    ///
    /// Opens a throwaway probe window and takes focus for a moment:
    /// Linux/X11 checks that the configured paste shortcut reaches it, macOS
    /// and Windows run a full paste round trip and read the result back. The
    /// probe window closes itself.
    #[arg(long)]
    pub(crate) deep: bool,
}

/// Arguments for testing the daemon paste path.
#[derive(Args, Debug)]
pub(crate) struct TestPasteCli {
    /// Text to insert through the running daemon's paste path.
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
    /// Print all available cleaning rules.
    List(RulesArgs),
    /// Run the rule pipeline against a string. No audio capture.
    Test {
        /// Text to run through the rule pipeline.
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
    /// Cleanup behavior tier. `safe` keeps semantic discourse markers such as
    /// comparative `like`; `aggressive` also deletes them. Defaults to
    /// `config.toml`'s `cleaning.profile`, then `safe`.
    #[arg(long, value_name = "PROFILE", value_parser = <CleaningProfile as std::str::FromStr>::from_str)]
    pub(crate) profile: Option<CleaningProfile>,

    /// Cleaning overrides shared with `start`.
    #[command(flatten)]
    pub(crate) cleaning_overrides: CleaningOverrides,
}

/// Common rule-disable and terminal-period flags for `start` and `rules`.
#[derive(Args, Debug, Default, PartialEq)]
pub(crate) struct CleaningOverrides {
    /// Keep the single terminal period that messaging-style cleanup removes by
    /// default. Overrides a configured `cleaning.keep_trailing_period = false`;
    /// conflicts with `--no-keep-trailing-period`.
    #[arg(long, conflicts_with = "no_keep_trailing_period")]
    pub(crate) keep_trailing_period: bool,

    /// Drop the single terminal period even when configured to keep it.
    /// Overrides a configured `cleaning.keep_trailing_period = true`;
    /// conflicts with `--keep-trailing-period`.
    #[arg(long, conflicts_with = "keep_trailing_period")]
    pub(crate) no_keep_trailing_period: bool,

    /// Disable a specific rule by name. Repeatable: `--disable-rule a --disable-rule b`.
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
