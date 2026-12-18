//! Process-level `config show` contract tests.

#[allow(dead_code)]
mod common;
use common::isolated_parakit;

#[test]
fn config_show_reports_resolved_model_selection() {
    for (name, config, model, preset, quantize, cleaning) in [
        (
            "default",
            "",
            "(default: hosted Q8_0)",
            "(default: cohere-transcribe-2-nano)",
            "q8_0",
            "true",
        ),
        (
            "local",
            "[daemon]\nmodel = 'custom.gguf'\n",
            "custom.gguf",
            "(not applicable: local model)",
            "(from model file)",
            "true",
        ),
        (
            "default-q6",
            "[daemon]\nquantize = 'q6_k'\n",
            "(default: cohere-transcribe-2-nano Q6_K)",
            "(default: cohere-transcribe-2-nano)",
            "q6_k",
            "true",
        ),
        (
            "preset",
            "[daemon]\nmodel_preset = 'qwen3-asr-0.6b'\nlanguage = ' AUTO '\n",
            "(preset: qwen3-asr-0.6b)",
            "qwen3-asr-0.6b",
            "q8_0",
            "true",
        ),
        (
            "cohere",
            "[daemon]\nmodel_preset = 'cohere-transcribe-2-nano'\nquantize = 'q6_k'\nlanguage = ' Japanese '\n[cohere]\ntranscript_mode = 'verbatim'\n",
            "(preset: cohere-transcribe-2-nano)",
            "cohere-transcribe-2-nano",
            "q6_k",
            "true",
        ),
        (
            "cohere-2b",
            "[daemon]\nmodel_preset = 'cohere-transcribe-2'\n[cohere]\n",
            "(preset: cohere-transcribe-2)",
            "cohere-transcribe-2",
            "q8_0",
            "true",
        ),
        (
            "cohere-opt-out",
            "[daemon]\nmodel_preset = 'cohere-transcribe-2-nano'\n[cleaning]\nenabled = false\n",
            "(preset: cohere-transcribe-2-nano)",
            "cohere-transcribe-2-nano",
            "q8_0",
            "false",
        ),
    ] {
        let root = common::fixture_root_with_files("cli-contracts", name, &["config.toml"])
            .canonicalize()
            .unwrap();
        let config_path = root.join("config.toml");
        if name == "local" {
            write_parakeet_metadata(&root.join(model));
        }
        std::fs::write(&config_path, config).unwrap();
        let output = isolated_parakit(&root)
            .current_dir(&root)
            .arg("--config")
            .arg(config_path)
            .args(["config", "show"])
            .output()
            .expect("parakit should run");

        assert!(output.status.success(), "{name}: {output:?}");
        assert!(output.stderr.is_empty(), "{name}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let (language, mode) = if name == "cohere" {
            ("ja", "verbatim")
        } else {
            ("auto", "clean")
        };
        let daemon_language = stdout
            .lines()
            .skip_while(|line| *line != "  daemon:")
            .skip(1)
            .take_while(|line| line.starts_with("    "))
            .find(|line| line.starts_with("    language: "));
        assert_eq!(
            daemon_language,
            Some(format!("    language: {language}").as_str()),
            "{name}: {stdout}"
        );
        assert_eq!(
            stdout.lines().filter(|line| line.starts_with("    language: ")).count(),
            1,
            "{name}: {stdout}"
        );
        let cohere = stdout
            .lines()
            .skip_while(|line| *line != "  cohere:")
            .take(2)
            .collect::<Vec<_>>();
        assert_eq!(
            cohere,
            ["  cohere:", &format!("    transcript_mode: {mode}")],
            "{name}: {stdout}"
        );
        for expected in [
            format!("    model: {model}"),
            format!("    model_preset: {preset}"),
            format!("    quantize: {quantize}"),
        ] {
            assert!(
                stdout.contains(&expected),
                "{name}: missing {expected:?} in:\n{stdout}"
            );
        }
        assert_eq!(
            stdout.lines().skip_while(|line| *line != "  cleaning:").nth(1),
            Some(format!("    enabled: {cleaning}").as_str()),
            "{name}: {stdout}"
        );
        for expected in [
            "    device: (default: auto)",
            "    threads: (default: auto-detected)",
            "    paste_mode: (default: platform)",
            "    keep_transcript_clipboard: false",
            "    sounds: true",
            "    transcript_history: (default: 10)",
            "  hotkey:\n    context_fallback: false",
            "    profile: safe",
            "    keep_trailing_period: false",
            "    number_threshold: (default: 4)",
        ] {
            assert!(
                stdout.contains(expected),
                "missing {expected:?} in:\n{stdout}"
            );
        }
        #[cfg(target_os = "linux")]
        assert!(stdout.contains("    insertion_backend: (default: auto)"));
    }
}

fn write_parakeet_metadata(path: &std::path::Path) {
    // The backend probe can identify a model from metadata alone.
    let mut gguf = b"GGUF".to_vec();
    gguf.extend(3u32.to_le_bytes()); // Version
    gguf.extend(0u64.to_le_bytes()); // Tensors
    gguf.extend(1u64.to_le_bytes()); // Metadata entries
    gguf.extend(20u64.to_le_bytes());
    gguf.extend(b"general.architecture");
    gguf.extend(8u32.to_le_bytes()); // String type
    gguf.extend(12u64.to_le_bytes());
    gguf.extend(b"parakeet-tdt");
    gguf.resize(gguf.len().next_multiple_of(32), 0);
    std::fs::write(path, gguf).unwrap();
}

#[test]
fn config_show_warns_about_ignored_controls_without_failing() {
    let root =
        common::fixture_root_with_files("cli-contracts", "inactive-controls", &["config.toml"])
            .canonicalize()
            .unwrap();
    write_parakeet_metadata(&root.join("parakeet.gguf"));
    let cases: &[(&str, &[&str])] = &[
        (
            "[daemon]\nmodel = 'parakeet.gguf'\nlanguage = 'en'\n[qwen]\nmax_new_tokens = 256\ncontext_on_default_hotkey = true\ncontext_dictations = 0\ncontext_max_age_minutes = 1\n[cohere]\ntranscript_mode = 'verbatim'\n",
            &[
                "daemon.language",
                "qwen.max_new_tokens",
                "qwen.context_on_default_hotkey",
                "qwen.context_dictations",
                "qwen.context_max_age_minutes",
                "cohere.transcript_mode",
            ],
        ),
        (
            "[daemon]\nmodel = 'parakeet.gguf'\nlanguage = ' AUTO '\n[hotkey]\ncontext_fallback = true\n",
            &[],
        ),
        (
            "[daemon]\nmodel_preset = 'qwen3-asr-1.7b'\n[hotkey]\ncontext_fallback = true\n",
            &["hotkey.context_fallback"],
        ),
        (
            "[daemon]\nlanguage = 'Russian'\n",
            &["daemon.language"],
        ),
        (
            "[daemon]\nmodel = 'missing-local-model.gguf'\n",
            &["backend", "missing-local-model.gguf"],
        ),
    ];
    for &(config, expected_warnings) in cases {
        let config_path = root.join("config.toml");
        std::fs::write(&config_path, config).unwrap();
        for quiet in [false, true] {
            let output = isolated_parakit(&root)
                .current_dir(&root)
                .arg("--config")
                .arg(&config_path)
                .arg("config")
                .args(quiet.then_some("show"))
                .args(quiet.then_some("--quiet"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{config}: {output:?}");
            assert_eq!(output.stdout.is_empty(), quiet, "{config}: {output:?}");
            if !quiet && config.contains("context_fallback = true") {
                assert!(String::from_utf8_lossy(&output.stdout).contains("context_fallback: true"));
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                stderr.is_empty(),
                expected_warnings.is_empty(),
                "{config}: {stderr}"
            );
            for &expected in expected_warnings {
                assert!(stderr.contains(expected), "{config}: {stderr}");
            }
        }
    }
}

#[test]
fn removed_language_config_keys_point_to_daemon_language() {
    let root = common::fixture_root_with_files(
        "cli-contracts",
        "removed-language-config",
        &["config.toml"],
    );
    let config_path = root.join("config.toml");
    for section in ["qwen", "cohere"] {
        std::fs::write(&config_path, format!("[{section}]\nlanguage = 'en'\n")).unwrap();
        let output = isolated_parakit(&root)
            .arg("--config")
            .arg(&config_path)
            .args(["config", "show"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{section}: {output:?}");
        assert!(output.stdout.is_empty(), "{section}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("unknown field `language`"), "{stderr}");
        assert!(stderr.contains("daemon.language"), "{stderr}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn config_show_reports_explicit_insertion_backend() {
    let root =
        common::fixture_root_with_files("cli-contracts", "insertion-backend", &["config.toml"]);
    let config_path = root.join("config.toml");
    std::fs::write(&config_path, "[daemon]\ninsertion_backend = 'x11'\n").unwrap();
    let output = isolated_parakit(&root)
        .arg("--config")
        .arg(config_path)
        .args(["config", "show"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("    insertion_backend: x11"));
}
