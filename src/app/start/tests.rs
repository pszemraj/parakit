//! Startup model selection, worker settings and singleton behavior.

use super::*;
use clap::Parser;

#[test]
fn held_daemon_lock_requires_a_responsive_control_endpoint() {
    ensure_existing_daemon_responsive(true).unwrap();
    let error = ensure_existing_daemon_responsive(false).unwrap_err();
    assert!(error
        .to_string()
        .contains("control endpoint is unavailable"));
}

#[test]
fn explicit_gpu_validation_runs_before_default_model_fetch() {
    let start = match Cli::parse_from(["parakit", "start", "--device", "gpu"]).command {
        Some(Commands::Start(start)) => start,
        other => panic!("expected Commands::Start, got {other:?}"),
    };
    let config = ConfigFile::default();
    let fetched_default = std::cell::Cell::new(false);

    let err = resolve_engine_config_with_validator(
        &start,
        &config,
        |_, _| {
            fetched_default.set(true);
            Ok(PathBuf::from("target/tmp/default-model.gguf"))
        },
        |device_mode| {
            assert_eq!(device_mode, DeviceMode::Gpu);
            anyhow::bail!("gpu unavailable")
        },
    )
    .unwrap_err();

    assert_eq!(err.to_string(), "gpu unavailable");
    assert!(!fetched_default.get());
}

#[test]
fn startup_precision_selection_preserves_cli_config_and_local_path_precedence() {
    let config: ConfigFile =
        toml::from_str("[daemon]\nmodel_preset = 'parakeet-v2'\nquantize = 'q6_k'\n").unwrap();
    for (args, settings, preset, quantization) in [
        (
            vec![],
            ConfigFile::default(),
            ModelPreset::CohereTranscribe2Nano,
            ModelQuantization::Q8,
        ),
        (
            vec!["--quantize", "q6_k"],
            ConfigFile::default(),
            ModelPreset::CohereTranscribe2Nano,
            ModelQuantization::Q6K,
        ),
        (
            vec![],
            toml::from_str("[daemon]\nmodel_preset = 'parakeet-v2'\nquantize = 'q6_k'\n").unwrap(),
            ModelPreset::ParakeetV2,
            ModelQuantization::Q6K,
        ),
        (
            vec!["--model-preset", "parakeet-ultra", "--quantize", "q8_0"],
            config,
            ModelPreset::ParakeetUltra,
            ModelQuantization::Q8,
        ),
    ] {
        let Some(Commands::Start(start)) =
            Cli::parse_from(["parakit", "start"].into_iter().chain(args)).command
        else {
            unreachable!()
        };
        let resolved = resolve_engine_config_with_validator(
            &start,
            &settings,
            |actual_preset, actual_quantization| {
                assert_eq!((actual_preset, actual_quantization), (preset, quantization));
                Ok(PathBuf::from("selected.gguf"))
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(resolved.model_preset, Some(preset));
    }
    let Some(Commands::Start(start)) =
        Cli::parse_from(["parakit", "start", "-m", "custom.gguf"]).command
    else {
        unreachable!()
    };
    let config = toml::from_str("[daemon]\nquantize = 'q6_k'\n").unwrap();
    let resolved = resolve_engine_config_with_validator(
        &start,
        &config,
        |_, _| panic!("local files must not acquire another model"),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(resolved.model_path, PathBuf::from("custom.gguf"));
    assert!(Cli::try_parse_from([
        "parakit",
        "start",
        "-m",
        "custom.gguf",
        "--quantize",
        "q6_k"
    ])
    .is_err());
    let Some(Commands::Start(start)) =
        Cli::parse_from(["parakit", "start", "--quantize", "q6_k"]).command
    else {
        unreachable!()
    };
    let config = toml::from_str("[daemon]\nmodel = 'custom.gguf'\n").unwrap();
    let error = resolve_engine_config_with_validator(
        &start,
        &config,
        |_, _| panic!("invalid selection must not fetch"),
        |_| Ok(()),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("use --model-preset"));
    assert_eq!(
        ensure_model_prerequisites(&start, &config, None)
            .unwrap_err()
            .to_string(),
        error
    );
}

#[test]
fn unsupported_language_does_not_block_parakeet_acquisition() {
    let models_dir = crate::test_support::fixture_root("start-tests", "unsupported-language");
    for use_cli_preset in [true, false] {
        let mut args = vec!["parakit", "start", "--language", "en"];
        let mut config = ConfigFile::default();
        if use_cli_preset {
            args.extend(["--model-preset", "parakeet-redux"]);
        } else {
            config.daemon.model_preset = Some(ModelPreset::ParakeetRedux);
        }
        let Some(Commands::Start(start)) = Cli::parse_from(args).command else {
            unreachable!();
        };
        let resolved = resolve_engine_config_with_validator(
            &start,
            &config,
            |preset, _| {
                assert_eq!(preset, ModelPreset::ParakeetRedux);
                Ok("redux.gguf".into())
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(resolved.inference.language.code(), "en");
        ensure_model_prerequisites(&start, &config, Some(&models_dir)).unwrap();
    }
    std::fs::remove_dir_all(models_dir).unwrap();
}

#[test]
fn preflight_rejects_invalid_cached_preset_models() {
    const CHILD: &str = "PARAKIT_CACHED_MODEL_PREFLIGHT_CHILD";
    // Inspecting native model metadata temporarily redirects process-wide stderr.
    if std::env::var_os(CHILD).is_none() {
        let output = crate::test_support::exact_test_command(
            "app::start::tests::preflight_rejects_invalid_cached_preset_models",
        )
        .env(CHILD, "1")
        .output()
        .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let models_dir = crate::test_support::fixture_root("start-tests", "cached-models");
    let start = StartCli::default();
    for (preset, quantization) in [
        (ModelPreset::ParakeetV3, ModelQuantization::Q8),
        (ModelPreset::CohereTranscribe2Nano, ModelQuantization::Q6K),
        (ModelPreset::ParakeetV3, ModelQuantization::Q6K),
    ] {
        let mut config = ConfigFile::default();
        config.daemon.device = Some(DeviceMode::Cpu);
        config.daemon.model_preset = Some(preset);
        config.daemon.quantize = Some(quantization);
        if quantization == ModelQuantization::Q8
            || matches!(preset.q6_artifact(), parakit::models::Q6Artifact::Hosted(_))
        {
            ensure_model_prerequisites(&start, &config, Some(&models_dir)).unwrap();
        }
        let path = match quantization {
            ModelQuantization::Q8 => fetch::preset_cache_path(&models_dir, preset),
            ModelQuantization::Q6K => fetch::preset_q6_cache_path(&models_dir, preset),
        };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"invalid").unwrap();
        let error = ensure_model_prerequisites(&start, &config, Some(&models_dir))
            .unwrap_err()
            .to_string();
        assert!(error.contains("failed to detect backend"), "{error}");
        assert!(error.contains(&path.display().to_string()), "{error}");
        config.daemon.model_preset = None;
        config.daemon.model = Some(path);
        config.daemon.quantize = None;
        assert_eq!(
            ensure_model_prerequisites(&start, &config, Some(&models_dir))
                .unwrap_err()
                .to_string(),
            error,
        );
    }
    std::fs::remove_dir_all(models_dir).unwrap();
}

#[test]
fn worker_settings_preserve_defaults_config_and_cli_precedence() {
    use crate::daemon::inject::PasteMode;

    let defaults = ConfigFile::default();
    let mut configured = ConfigFile::default();
    configured.daemon.model_idle_minutes = Some(2);
    configured.daemon.paste_mode = Some(PasteMode::Direct);
    configured.daemon.keep_transcript_clipboard = Some(true);
    configured.logging.dir = Some(PathBuf::from("target/tmp/config-logs"));

    let cases = [
        (
            &defaults,
            &[][..],
            daemon::model_lifecycle::DEFAULT_MODEL_IDLE_MINUTES,
            crate::config::default_paste_mode(),
            false,
            None,
        ),
        (
            &configured,
            &[][..],
            2,
            PasteMode::Direct,
            true,
            Some("JSONL to target/tmp/config-logs"),
        ),
        (
            &configured,
            &[
                "--model-idle-minutes",
                "0",
                "--paste-mode",
                "standard",
                "--no-keep-transcript-clipboard",
                "--log-dir",
                "target/tmp/cli-logs",
            ][..],
            0,
            PasteMode::Standard,
            false,
            Some("JSONL to target/tmp/cli-logs"),
        ),
        (
            &defaults,
            &["--keep-transcript-clipboard"][..],
            daemon::model_lifecycle::DEFAULT_MODEL_IDLE_MINUTES,
            crate::config::default_paste_mode(),
            true,
            None,
        ),
    ];
    for (config, args, minutes, paste_mode, keep_clipboard, expected_log) in cases {
        let cli = Cli::parse_from(["parakit", "start"].into_iter().chain(args.iter().copied()));
        let Some(Commands::Start(start)) = cli.command else {
            panic!("expected start command");
        };
        let (settings, log_summary) = resolve_worker_settings(&start, config);
        assert_eq!(settings.model_idle_minutes, minutes, "{args:?}");
        assert_eq!(settings.paste_mode, paste_mode, "{args:?}");
        assert_eq!(
            settings.keep_transcript_clipboard, keep_clipboard,
            "{args:?}"
        );
        assert_eq!(
            settings.data_log.is_some(),
            expected_log.is_some(),
            "{args:?}"
        );
        assert_eq!(log_summary.as_deref(), expected_log, "{args:?}");
    }

    // (dictations, history, on_default_hotkey, context enabled, extra shortcut enabled)
    for (dictations, history, on_default, expected, expected_shortcut) in [
        (None, None, None, true, true),
        (Some(0), None, None, false, false),
        (None, Some(0), None, false, false),
        (Some(0), Some(0), None, false, false),
        (Some(2), Some(5), None, true, true),
        (None, None, Some(false), true, true),
        (None, None, Some(true), true, false),
        (Some(2), Some(5), Some(true), true, false),
        (Some(0), None, Some(true), false, false),
        (None, Some(0), Some(true), false, false),
    ] {
        let mut config = ConfigFile::default();
        config.qwen.context_dictations = dictations;
        config.qwen.context_on_default_hotkey = on_default;
        config.daemon.transcript_history = history;
        let limit = config.daemon.effective_transcript_history();
        let case = (dictations, history, on_default);
        assert_eq!(config.qwen.context_enabled(limit), expected, "{case:?}");
        for fallback in [false, true] {
            config.hotkey.context_fallback = fallback;
            assert_eq!(
                config.context_shortcut_enabled(true),
                expected_shortcut,
                "{case:?}"
            );
            assert_eq!(config.context_shortcut_enabled(false), fallback, "{case:?}");
        }
    }
}
