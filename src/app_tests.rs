//! Native log filtering and startup-configuration resolution regressions.

use super::*;

const GGML_LOG_LEVEL_DEBUG: i32 = 1;
const GGML_LOG_LEVEL_INFO: i32 = 2;
const GGML_LOG_LEVEL_ERROR: i32 = 4;

#[test]
fn word_replacements_reach_rules_and_daemon_cleaners() {
    let variants: Vec<String> = (0..16)
        .map(|mask| {
            "quan"
                .chars()
                .enumerate()
                .map(|(index, ch)| {
                    if mask & (1 << index) == 0 {
                        ch
                    } else {
                        ch.to_ascii_uppercase()
                    }
                })
                .collect()
        })
        .collect();
    let input = format!(
        "{}; quandary aquan quan_thing cost rust and RUST or Rust. QUÁN, QUX and foo or bar",
        variants.join(", ")
    );
    let expected = format!(
        "{}; quandary aquan quan_thing $5 Rust and RUST or Rust. Quán, qwen3 and bar or foo",
        ["Qwen"; 16].join(", ")
    );
    for profile in ["safe", "aggressive"] {
        let path = crate::test_support::write_config_fixture(
            "parakit-app-test",
            profile,
            &format!(
                "
                [cleaning]
                profile = '{profile}'

                [[rules.user]]
                name = 'replace-word:rename-quen'
                position = 'last'
                pattern = '(QU)X'
                replacement = '${{1}}EN'

                [replacements]
                quan = 'Qwen'
                'quán' = 'Quán'
                quen = 'qwen3'
                qwen = 'qwen3'
                foo = 'bar'
                bar = 'foo'
                cost = {{ replacement = '$5' }}
                rust = {{ replacement = 'Rust', case_sensitive = true }}
                "
            ),
        );
        let config = config::load_from_path(&path).unwrap();
        let cli = Cli::parse_from(["parakit", "start"]);
        let Some(Commands::Start(start)) = cli.command else {
            panic!("expected start")
        };
        let cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
        assert_eq!(cleaner.clean_text(&input), expected, "{profile}");
        let cleaner = build_rules_cleaner(&RulesArgs::default(), &config).unwrap();
        let result = cleaner.clean(&input);
        assert_eq!(result.text, expected);
        for (name, matches) in [
            ("replace-word:quan", Some(16)),
            ("replace-word:rust", Some(1)),
            ("replace-word:bar", Some(1)),
            ("replace-word:foo", Some(1)),
            ("replace-word:rename-quen", Some(1)),
            ("replace-word:qwen", None),
        ] {
            let observed = result.rules_fired.iter().find(|hit| hit.name == name);
            assert_eq!(observed.map(|hit| hit.matches), matches, "{name}");
        }
    }
}

#[test]
fn word_replacements_keep_exact_output_case_and_obey_cleaning_controls() {
    let mut config = ConfigFile::default();
    config
        .replacements
        .insert("quan".into(), config::WordReplacement::Text("qwen".into()));
    let cli = Cli::parse_from(["parakit", "start"]);
    let Some(Commands::Start(start)) = cli.command else {
        panic!("expected start")
    };
    let cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
    assert_eq!(cleaner.clean_text("quan"), "qwen");
    let identity = cleaner.ruleset_id().to_owned();
    config
        .replacements
        .insert("quan".into(), config::WordReplacement::Text("Qwen".into()));
    let cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
    assert_ne!(cleaner.ruleset_id(), identity);
    let identity = cleaner.ruleset_id().to_owned();
    config.replacements.insert(
        "quan".into(),
        config::WordReplacement::Options {
            replacement: "Qwen".into(),
            case_sensitive: true,
        },
    );
    let cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
    assert_eq!(cleaner.clean_text("Try quan and QUAN"), "Try Qwen and QUAN");
    assert_ne!(cleaner.ruleset_id(), identity);
    config
        .cleaning
        .disabled_rules
        .push("replace-word:quan".into());
    let cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
    assert_eq!(cleaner.clean_text("quan"), "Quan");
    config.cleaning.enabled = Some(false);
    assert!(build_cli_cleaner(&start, &config).unwrap().is_none());
}

#[test]
fn post_cleaning_defaults_on_and_cohere_verbatim_is_independent() {
    use clap::ValueEnum;
    use parakit::models::cohere::TranscriptMode;

    let cases: &[(Option<bool>, &[&str], TranscriptMode, bool)] = &[
        (None, &[], TranscriptMode::Clean, true),
        (
            None,
            &["--cohere-transcript-mode", "verbatim"],
            TranscriptMode::Verbatim,
            true,
        ),
        (
            Some(false),
            &["--cleaning-profile", "aggressive"],
            TranscriptMode::Clean,
            false,
        ),
        (Some(true), &[], TranscriptMode::Clean, true),
        (
            Some(false),
            &["--cohere-transcript-mode", "verbatim"],
            TranscriptMode::Verbatim,
            false,
        ),
        (
            Some(false),
            &["--cleaning", "--cohere-transcript-mode", "verbatim"],
            TranscriptMode::Verbatim,
            true,
        ),
        (
            Some(true),
            &["--no-cleaning", "--cohere-transcript-mode", "verbatim"],
            TranscriptMode::Verbatim,
            false,
        ),
    ];
    for preset in ModelPreset::value_variants()
        .iter()
        .copied()
        .map(Some)
        .chain([None])
    {
        let mut config = ConfigFile::default();
        config.daemon.model_preset = preset;
        config.daemon.model = preset.is_none().then(|| PathBuf::from("local-cohere.gguf"));
        config.replacements.insert(
            "livro".into(),
            config::WordReplacement::Text("romance".into()),
        );
        let cases = if preset.is_some_and(|preset| preset.backend() != BackendFamily::CohereV2) {
            &cases[..1]
        } else {
            cases
        };
        for &(configured, flags, native_mode, enabled) in cases {
            config.cleaning.enabled = configured;
            let cli = Cli::parse_from(
                ["parakit", "start"]
                    .into_iter()
                    .chain(flags.iter().copied()),
            );
            let Some(Commands::Start(start)) = cli.command else {
                panic!("expected start")
            };
            assert_eq!(
                start
                    .effective_inference_options(&config)
                    .unwrap()
                    .cohere
                    .transcript_mode,
                native_mode,
                "{preset:?}, {flags:?}"
            );
            let cleaner = build_cli_cleaner(&start, &config).unwrap();
            assert_eq!(cleaner.is_some(), enabled, "{preset:?}, {flags:?}");
            let raw = "Comprei um livro.";
            let text = cleaner.map_or_else(|| raw.to_owned(), |cleaner| cleaner.clean_text(raw));
            assert_eq!(
                text,
                if enabled { "Comprei romance" } else { raw },
                "{preset:?}, {flags:?}"
            );
        }
    }
}

#[test]
fn calendar_years_convert_before_earlier() {
    for profile in [
        rules::CleaningProfile::Safe,
        rules::CleaningProfile::Aggressive,
    ] {
        for threshold in [4.0, 10.0, 10_000.0] {
            let mut config = ConfigFile::default();
            config.cleaning.profile = Some(profile);
            config.cleaning.number_threshold = Some(threshold);
            let cli = Cli::parse_from(["parakit", "start"]);
            let Some(Commands::Start(start)) = cli.command else {
                panic!("expected start");
            };
            let cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
            let result = cleaner.clean("In twenty twenty five and earlier");
            assert_eq!(
                result.text, "In 2025 and earlier",
                "{profile:?}/{threshold}"
            );
            assert_eq!(result.rules_fired.len(), 1);
            assert_eq!(result.rules_fired[0].name, "calendar-years");
            assert_eq!(result.rules_fired[0].matches, 1);
        }
    }
}

#[test]
fn configured_repetition_exceptions_reach_daemon_and_rules_cleaners() {
    for profile in ["safe", "aggressive"] {
        let path = crate::test_support::write_config_fixture(
            "parakit-app-test",
            &format!("repetition-exceptions-{profile}"),
            &format!(
                "[cleaning]\nprofile = '{profile}'\nrepetition_exceptions = ['Paddle', 'chinny chin chin']\n"
            ),
        );
        let config = config::load_from_path(&path).unwrap();
        let cli = Cli::parse_from(["parakit", "start"]);
        let Some(Commands::Start(start)) = cli.command else {
            panic!("expected start");
        };
        let daemon_cleaner = build_cli_cleaner(&start, &config).unwrap().unwrap();
        let rules_cleaner = build_rules_cleaner(&RulesArgs::default(), &config).unwrap();
        for cleaner in [daemon_cleaner, rules_cleaner] {
            assert_eq!(
                cleaner.clean_text("Um, paddle paddle chinny chin chin where where."),
                "Paddle paddle chinny chin chin where",
                "{profile}"
            );
        }
    }
}

#[test]
fn source_rebuild_dispatch_preserves_legacy_and_selects_new_checkpoints() {
    fn source(args: &[&str]) -> Result<FetchSource> {
        let cli = Cli::parse_from(["parakit", "fetch"].into_iter().chain(args.iter().copied()));
        let Some(Commands::Fetch(fetch)) = cli.command else {
            panic!("expected fetch");
        };
        resolve_fetch_source(&fetch)
    }
    assert_eq!(
        source(&[
            "--from-source",
            "--model-preset",
            "parakeet-v3",
            "--keep-nemo",
            "--keep-f16"
        ])
        .unwrap(),
        FetchSource::OfficialNemo {
            keep_nemo: true,
            keep_f16: true,
        }
    );
    assert_eq!(
        source(&["--from-source", "--model-preset", "parakeet-v3"]).unwrap(),
        FetchSource::OfficialNemo {
            keep_nemo: false,
            keep_f16: false,
        }
    );
    assert_eq!(
        source(&[
            "--from-source",
            "--model-preset",
            "parakeet-redux",
            "--checkpoint-dir",
            "snapshot",
            "--keep-f16",
        ])
        .unwrap(),
        FetchSource::PresetSource {
            preset: ModelPreset::ParakeetRedux,
            checkpoint_dir: Some(PathBuf::from("snapshot")),
            keep_f16: true,
        }
    );
    assert_eq!(
        source(&["--from-source", "--checkpoint-dir", "snapshot"]).unwrap(),
        FetchSource::PresetSource {
            preset: ModelPreset::ParakeetUltra,
            checkpoint_dir: Some(PathBuf::from("snapshot")),
            keep_f16: false,
        }
    );
    assert_eq!(
        source(&["--from-source"]).unwrap(),
        FetchSource::PresetSource {
            preset: ModelPreset::ParakeetUltra,
            checkpoint_dir: None,
            keep_f16: false,
        }
    );
    assert!(source(&["--from-source", "--model-preset", "parakeet-v2"])
        .unwrap_err()
        .to_string()
        .contains("parakeet-v2 source rebuilding is not available"));
    assert!(source(&[
        "--from-source",
        "--model-preset",
        "parakeet-ultra",
        "--keep-nemo",
    ])
    .is_err());
}

#[test]
fn q6_fetch_selects_local_quantization_and_rejects_conflicting_inputs() {
    for preset in [
        ModelPreset::ParakeetV2,
        ModelPreset::ParakeetV3,
        ModelPreset::Qwen3Asr06b,
        ModelPreset::Qwen3Asr17b,
        ModelPreset::ParakeetUltra,
        ModelPreset::ParakeetRedux,
    ] {
        let cli = Cli::parse_from([
            "parakit",
            "fetch",
            "--model-preset",
            preset.id(),
            "--quantize",
            "q6_k",
        ]);
        let Some(Commands::Fetch(fetch)) = cli.command else {
            panic!("expected fetch")
        };
        assert_eq!(
            resolve_fetch_source(&fetch).unwrap(),
            FetchSource::PresetQ6(preset)
        );
    }
    let cli = Cli::parse_from(["parakit", "fetch", "--quantize", "q6_k"]);
    let Some(Commands::Fetch(fetch)) = cli.command else {
        panic!("expected fetch")
    };
    assert_eq!(
        resolve_fetch_source(&fetch).unwrap(),
        FetchSource::PresetQ6(ModelPreset::ParakeetUltra)
    );
    for args in [
        vec![
            "parakit",
            "fetch",
            "https://example.com/model.gguf",
            "--quantize",
            "q6_k",
        ],
        vec!["parakit", "fetch", "--from-source", "--quantize", "q6_k"],
        vec![
            "parakit",
            "fetch",
            "--model-preset",
            "qwen3-asr-0.6b",
            "--quantize",
            "q4_k",
        ],
        vec![
            "parakit",
            "fetch",
            "--model-preset",
            "qwen3-asr-0.6b",
            "--quantize",
            "q6_k",
            "--from-source",
        ],
    ] {
        assert!(Cli::try_parse_from(args).is_err());
    }
}

#[test]
fn held_daemon_lock_requires_a_responsive_control_endpoint() {
    ensure_existing_daemon_responsive(true).unwrap();
    let error = ensure_existing_daemon_responsive(false).unwrap_err();
    assert!(error
        .to_string()
        .contains("control endpoint is unavailable"));
}

#[test]
fn file_size_format_scales_units() {
    assert_eq!(format_file_size(999_000), "999 KB");
    assert_eq!(format_file_size(999_000_000), "999 MB");
    assert_eq!(format_file_size(1_500_000_000), "1.50 GB");
}

/// One [`native_log_decision`] input/output pair.
struct NativeLogCase {
    label: &'static str,
    level: i32,
    min_level: i32,
    last_allowed: bool,
    expect: NativeLogDecision,
}

/// The 8 assertion points from the four tests this table replaces:
/// suppressing INFO/DEBUG without `--verbose`, keeping WARN/ERROR without
/// `--verbose`, passing everything with `--verbose`, and CONT following
/// whatever `last_allowed` was.
const NATIVE_LOG_CASES: &[NativeLogCase] = &[
    NativeLogCase {
        label: "debug suppressed without verbose",
        level: GGML_LOG_LEVEL_DEBUG,
        min_level: GGML_LOG_LEVEL_WARN,
        last_allowed: true,
        expect: NativeLogDecision {
            allowed: false,
            next_last_allowed: Some(false),
        },
    },
    NativeLogCase {
        label: "info suppressed without verbose",
        level: GGML_LOG_LEVEL_INFO,
        min_level: GGML_LOG_LEVEL_WARN,
        last_allowed: true,
        expect: NativeLogDecision {
            allowed: false,
            next_last_allowed: Some(false),
        },
    },
    NativeLogCase {
        label: "warn kept without verbose",
        level: GGML_LOG_LEVEL_WARN,
        min_level: GGML_LOG_LEVEL_WARN,
        last_allowed: false,
        expect: NativeLogDecision {
            allowed: true,
            next_last_allowed: Some(true),
        },
    },
    NativeLogCase {
        label: "error kept without verbose",
        level: GGML_LOG_LEVEL_ERROR,
        min_level: GGML_LOG_LEVEL_WARN,
        last_allowed: false,
        expect: NativeLogDecision {
            allowed: true,
            next_last_allowed: Some(true),
        },
    },
    NativeLogCase {
        label: "debug passes with verbose",
        level: GGML_LOG_LEVEL_DEBUG,
        min_level: GGML_LOG_LEVEL_NONE,
        last_allowed: false,
        expect: NativeLogDecision {
            allowed: true,
            next_last_allowed: Some(true),
        },
    },
    NativeLogCase {
        label: "info passes with verbose",
        level: GGML_LOG_LEVEL_INFO,
        min_level: GGML_LOG_LEVEL_NONE,
        last_allowed: false,
        expect: NativeLogDecision {
            allowed: true,
            next_last_allowed: Some(true),
        },
    },
    NativeLogCase {
        label: "continuation follows a previously disallowed record",
        level: GGML_LOG_LEVEL_CONT,
        min_level: GGML_LOG_LEVEL_WARN,
        last_allowed: false,
        expect: NativeLogDecision {
            allowed: false,
            next_last_allowed: None,
        },
    },
    NativeLogCase {
        label: "continuation follows a previously allowed record",
        level: GGML_LOG_LEVEL_CONT,
        min_level: GGML_LOG_LEVEL_WARN,
        last_allowed: true,
        expect: NativeLogDecision {
            allowed: true,
            next_last_allowed: None,
        },
    },
];

#[test]
fn native_log_decision_matrix() {
    for case in NATIVE_LOG_CASES {
        assert_eq!(
            native_log_decision(case.level, case.min_level, case.last_allowed),
            case.expect,
            "{}",
            case.label
        );
    }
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
            ModelPreset::ParakeetUltra,
            ModelQuantization::Q8,
        ),
        (
            vec!["--quantize", "q6_k"],
            ConfigFile::default(),
            ModelPreset::ParakeetUltra,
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
        ensure_model_prerequisites(&start, &config)
            .unwrap_err()
            .to_string(),
        error
    );
}

#[test]
fn explicit_qwen_controls_reject_parakeet_before_download() {
    for use_cli_preset in [true, false] {
        let mut args = vec!["parakit", "start", "--qwen-language", "en"];
        let mut config = ConfigFile::default();
        if use_cli_preset {
            args.extend(["--model-preset", "parakeet-redux"]);
        } else {
            config.daemon.model_preset = Some(ModelPreset::ParakeetRedux);
        }
        let Some(Commands::Start(start)) = Cli::parse_from(args).command else {
            unreachable!();
        };
        let error = resolve_engine_config_with_validator(
            &start,
            &config,
            |_, _| panic!("invalid controls must not download"),
            |_| Ok(()),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("Qwen controls require"));
        assert_eq!(
            ensure_model_prerequisites(&start, &config)
                .unwrap_err()
                .to_string(),
            error
        );
    }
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
        assert_eq!(
            config.qwen.context_shortcut_enabled(limit),
            expected_shortcut,
            "{case:?}"
        );
    }
}

#[test]
fn wire_history_limit_rejects_zero_but_passes_through_none_and_positive_values() {
    // `history --limit 0` must be rejected here, not forwarded to the
    // daemon: an empty result for `limit: Some(0)` would make
    // `print_history` claim history is empty even when transcripts are
    // remembered, the same lie `ensure_history_enabled` exists to avoid.
    assert_eq!(
        wire_history_limit(Some(0)).unwrap_err().to_string(),
        "history --limit must be at least 1"
    );
    assert_eq!(wire_history_limit(None).unwrap(), None);
    assert_eq!(wire_history_limit(Some(5)).unwrap(), Some(5));
}
