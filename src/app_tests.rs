//! Native log filtering and startup-configuration resolution regressions.

use super::start::build_cli_cleaner;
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
            preset: ModelPreset::CohereTranscribe2Nano,
            checkpoint_dir: Some(PathBuf::from("snapshot")),
            keep_f16: false,
        }
    );
    assert_eq!(
        source(&["--from-source"]).unwrap(),
        FetchSource::PresetSource {
            preset: ModelPreset::CohereTranscribe2Nano,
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
fn q6_fetch_selects_preset_quantization_and_rejects_conflicting_inputs() {
    for preset in [
        ModelPreset::CohereTranscribe2Nano,
        ModelPreset::CohereTranscribe2,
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
        FetchSource::PresetQ6(ModelPreset::CohereTranscribe2Nano)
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
