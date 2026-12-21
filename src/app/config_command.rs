//! `parakit config` subcommands: show, path, init, and edit.

use super::*;
use crate::cli::{ConfigCli, ConfigCommand};
use crate::daemon::logging::{LogLevel, Logger};
use std::io::Write as _;

/// Run a `config` subcommand, defaulting to `show` when none is given.
///
/// # Arguments
///
/// * `cli` - Global config path and output options.
/// * `config_cli` - Parsed `config` subcommand.
///
/// # Returns
///
/// Success after the selected subcommand completes.
///
/// # Errors
///
/// Fails on path resolution, template writing, config validation, or editor
/// launch errors.
pub(super) fn run_config_command(cli: &Cli, config_cli: &ConfigCli) -> Result<()> {
    let path = config::config_path(cli.config.as_deref())?;
    let quiet = cli.quiet;
    match config_cli.command.as_ref().unwrap_or(&ConfigCommand::Show) {
        ConfigCommand::Path => {
            if !quiet {
                outln!("{}", path.display())?;
            }
        }
        ConfigCommand::Init { force } => {
            if *force && cli.config.is_none() && std::env::var_os("PARAKIT_CONFIG_PATH").is_some() {
                anyhow::bail!(
                    "PARAKIT_CONFIG_PATH was removed. Pass --config PATH or unset PARAKIT_CONFIG_PATH before using --force"
                );
            }
            init_config_file(&path, *force, quiet)?;
        }
        ConfigCommand::Show => {
            let config = config::load_from_path(&path, cli.config.is_some())?;
            print_config_show(&path, &config, quiet)?;
        }
        ConfigCommand::Edit => {
            edit_config_file(&path)?;
            if !quiet {
                outln!("If the running daemon uses this file, run `parakit restart` to apply your changes.")?;
            }
        }
    }
    Ok(())
}

/// Write the commented config template to the resolved config path.
///
/// # Errors
///
/// Returns an error if the config directory cannot be created, or if the
/// file already exists and `force` is `false`.
fn init_config_file(path: &Path, force: bool, quiet: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create config directory {}", parent.display()))?;
    }

    let mut open_options = std::fs::OpenOptions::new();
    open_options.write(true);
    if force {
        open_options.create(true).truncate(true);
    } else {
        open_options.create_new(true);
    }
    let mut file = match open_options.open(path) {
        Err(_) if path.is_dir() => anyhow::bail!("config path is a directory: {}", path.display()),
        Err(err) if !force && err.kind() == std::io::ErrorKind::AlreadyExists && path.is_file() => {
            anyhow::bail!(
                "config file {} already exists. Use --force to overwrite it",
                path.display()
            );
        }
        result => {
            result.with_context(|| format!("failed to create config file {}", path.display()))?
        }
    };
    file.write_all(config::TEMPLATE.as_bytes())
        .with_context(|| format!("failed to write config file {}", path.display()))?;

    if !quiet {
        outln!("wrote {}", path.display())?;
    }
    Ok(())
}

/// Check explicit model preferences without fetching weights or opening a session.
fn warn_inactive_settings(config: &ConfigFile) {
    let log = Logger::new(LogLevel::Quiet);
    let backend = match &config.daemon.model {
        Some(path) => match inspect_model_backend(path) {
            Ok(backend) => backend,
            Err(error) => {
                log.warn(format!(
                    "could not check model backend for {}: {error:#}",
                    path.display()
                ));
                return;
            }
        },
        None => config
            .daemon
            .model_preset
            .unwrap_or_default()
            .backend()
            .to_string(),
    };
    let family = BackendFamily::from_crispasr_str(&backend);
    let mut inactive = Vec::new();
    if config.daemon.language.ignored_by(family) {
        inactive.push("daemon.language");
    }
    let qwen = &config.qwen;
    if family != Some(BackendFamily::Qwen3) {
        for (key, present) in [
            ("qwen.max_new_tokens", qwen.max_new_tokens.is_some()),
            (
                "qwen.context_on_default_hotkey",
                qwen.context_on_default_hotkey.is_some(),
            ),
            ("qwen.context_dictations", qwen.context_dictations.is_some()),
            (
                "qwen.context_max_age_minutes",
                qwen.context_max_age_minutes.is_some(),
            ),
        ] {
            if present {
                inactive.push(key);
            }
        }
    }
    if family != Some(BackendFamily::CohereV2) && config.cohere.transcript_mode.is_some() {
        inactive.push("cohere.transcript_mode");
    }
    if family.is_some_and(BackendFamily::supports_prior_context) && config.hotkey.context_fallback {
        inactive.push("hotkey.context_fallback");
    }
    if !inactive.is_empty() {
        log.warn(format!(
            "inactive settings for {backend}: {}",
            inactive.join(", ")
        ));
    }
}

/// Print the resolved config path and effective merged values.
///
/// # Errors
///
/// Returns an error if stdout cannot be written.
fn print_config_show(path: &Path, config: &ConfigFile, quiet: bool) -> Result<()> {
    warn_inactive_settings(config);
    if quiet {
        return Ok(());
    }

    outln!("parakit config")?;
    outln!("  path: {}", path.display())?;
    outln!("  exists: {}", path.is_file())?;
    outln!("  daemon:")?;
    outln!("    language: {}", config.daemon.language.code())?;
    outln!(
        "    model: {}",
        config
            .daemon
            .model
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| config.daemon.model_preset.map_or_else(
                || match config.daemon.quantize.unwrap_or_default() {
                    ModelQuantization::Q8 => "(default: hosted Q8_0)".to_owned(),
                    ModelQuantization::Q6K => format!("(default: {} Q6_K)", ModelPreset::default()),
                },
                |preset| format!("(preset: {})", preset.id())
            ))
    )?;
    outln!(
        "    model_preset: {}",
        if config.daemon.model.is_some() {
            "(not applicable: local model)".to_owned()
        } else {
            config
                .daemon
                .model_preset
                .map(|preset| preset.to_string())
                .unwrap_or_else(|| format!("(default: {})", ModelPreset::default()))
        }
    )?;
    outln!(
        "    quantize: {}",
        if config.daemon.model.is_some() {
            "(from model file)"
        } else {
            config.daemon.quantize.unwrap_or_default().as_str()
        }
    )?;
    outln!(
        "    device: {}",
        if config.daemon.device.is_some() {
            config.daemon.effective_device().as_str().to_string()
        } else {
            format!("(default: {})", config.daemon.effective_device().as_str())
        }
    )?;
    outln!(
        "    threads: {}",
        config
            .daemon
            .threads
            .map(|t| t.to_string())
            .unwrap_or_else(|| "(default: auto-detected)".to_string())
    )?;
    outln!(
        "    paste_mode: {}",
        if config.daemon.paste_mode.is_some() {
            config.daemon.effective_paste_mode().label().to_string()
        } else {
            "(default: platform)".to_string()
        }
    )?;
    #[cfg(target_os = "linux")]
    outln!(
        "    insertion_backend: {}",
        config.daemon.insertion_backend.map_or_else(
            || "(default: auto)".to_owned(),
            |backend| backend.label().to_owned()
        )
    )?;
    outln!(
        "    keep_transcript_clipboard: {}",
        config.daemon.keep_transcript_clipboard()
    )?;
    outln!("    sounds: {}", config.daemon.sounds_enabled())?;
    outln!("    verbose: {}", config.daemon.verbose())?;
    outln!(
        "    model_idle_minutes: {}",
        config.daemon.effective_model_idle_minutes()
    )?;
    outln!(
        "    transcript_history: {}",
        config
            .daemon
            .transcript_history
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!(
                "(default: {})",
                config.daemon.effective_transcript_history()
            ))
    )?;
    let options = config.inference_options();
    outln!("  qwen:")?;
    outln!("    max_new_tokens: {}", options.qwen_max_new_tokens)?;
    outln!(
        "    context_on_default_hotkey: {}",
        config.qwen.context_on_default_hotkey()
    )?;
    outln!(
        "    context_dictations: {}",
        config.qwen.context_dictations()
    )?;
    outln!(
        "    context_max_age_minutes: {}",
        config.qwen.context_max_age_minutes()
    )?;
    outln!("  cohere:")?;
    outln!(
        "    transcript_mode: {}",
        options.cohere_transcript_mode.as_str()
    )?;
    outln!("  cleaning:")?;
    outln!("    enabled: {}", config.cleaning.enabled())?;
    outln!("    profile: {}", config.cleaning.effective_profile())?;
    outln!(
        "    keep_trailing_period: {}",
        config.cleaning.keep_trailing_period()
    )?;
    outln!(
        "    number_threshold: {}",
        config
            .cleaning
            .number_threshold
            .map(|value| value.to_string())
            .unwrap_or_else(|| format!("(default: {})", rules::DEFAULT_NUMBER_THRESHOLD))
    )?;
    outln!(
        "    repetition_exceptions: {:?}",
        config.cleaning.repetition_exceptions
    )?;
    outln!("    disabled_rules: {:?}", config.cleaning.disabled_rules)?;
    outln!("  logging:")?;
    outln!(
        "    dir: {}",
        config
            .logging
            .dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(disabled)".to_string())
    )?;
    outln!("  hotkey:")?;
    outln!("    context_fallback: {}", config.hotkey.context_fallback)?;
    #[cfg(target_os = "linux")]
    {
        outln!(
            "    backend: {}",
            config
                .hotkey
                .backend
                .map(|b| b.label().to_string())
                .unwrap_or_else(|| "(default: auto)".to_string())
        )?;
    }
    outln!("  rules:")?;
    outln!("    user rules: {}", config.rules.user.len())?;
    for user_rule in &config.rules.user {
        outln!("      {} ({})", user_rule.name, user_rule.position.as_str())?;
    }
    outln!("  replacements:")?;
    for (source, target) in &config.replacements {
        outln!(
            "    {source:?} -> {:?} (case sensitive: {})",
            target.replacement(),
            target.case_sensitive()
        )?;
    }
    Ok(())
}

/// Open the config file in `$VISUAL` or `$EDITOR`, creating it from the
/// template first if it does not exist yet.
///
/// # Errors
///
/// Returns an error if the config path cannot be resolved, the template
/// cannot be written when the file is missing, neither `$VISUAL` nor
/// `$EDITOR` is set, the editor cannot be launched, or the editor exits
/// with a non-zero status.
fn edit_config_file(path: &Path) -> Result<()> {
    if !path.is_file() {
        init_config_file(path, false, true)?;
    }

    let visual = std::env::var("VISUAL").ok();
    let fallback = std::env::var("EDITOR").ok();
    let editor = configured_editor(visual.as_deref(), fallback.as_deref()).ok_or_else(|| {
        anyhow::anyhow!(
            "no editor configured: set $VISUAL or $EDITOR, or edit {} directly",
            path.display()
        )
    })?;
    let (program, arguments) = parse_editor_command(editor)?;

    let status = std::process::Command::new(&program)
        .args(arguments)
        .arg(path)
        .status()
        .with_context(|| format!("failed to launch editor command '{editor}'"))?;
    if !status.success() {
        anyhow::bail!("editor command '{editor}' exited with {status}");
    }
    Ok(())
}

fn configured_editor<'a>(visual: Option<&'a str>, fallback: Option<&'a str>) -> Option<&'a str> {
    visual
        .filter(|value| !value.trim().is_empty())
        .or_else(|| fallback.filter(|value| !value.trim().is_empty()))
}

fn parse_editor_command(editor: &str) -> Result<(String, Vec<String>)> {
    let mut words = shlex::split(editor)
        .ok_or_else(|| anyhow::anyhow!("invalid editor command '{editor}': unmatched quote"))?;
    if words.first().is_none_or(String::is_empty) {
        anyhow::bail!("invalid editor command '{editor}': missing executable");
    }
    let program = words.remove(0);
    Ok((program, words))
}

#[cfg(test)]
#[path = "config_command_tests.rs"]
mod tests;
