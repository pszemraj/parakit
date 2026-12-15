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
            "[daemon]\nmodel_preset = 'qwen3-asr-0.6b'\n",
            "(preset: qwen3-asr-0.6b)",
            "qwen3-asr-0.6b",
            "q8_0",
            "true",
        ),
        (
            "cohere",
            "[daemon]\nmodel_preset = 'cohere-transcribe-2-nano'\nquantize = 'q6_k'\n[cohere]\nlanguage = ' JA '\ntranscript_mode = 'verbatim'\n",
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
        let root = common::fixture_root_with_files("cli-contracts", name, &["config.toml"]);
        let config_path = root.join("config.toml");
        std::fs::write(&config_path, config).unwrap();
        let output = isolated_parakit(&root)
            .env("PARAKIT_CONFIG_PATH", config_path)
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
        let cohere = stdout
            .lines()
            .skip_while(|line| *line != "  cohere:")
            .take(3)
            .collect::<Vec<_>>();
        assert_eq!(
            cohere,
            ["  cohere:", &format!("    language: {language}"), &format!("    transcript_mode: {mode}")],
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

#[cfg(target_os = "linux")]
#[test]
fn config_show_reports_explicit_insertion_backend() {
    let root =
        common::fixture_root_with_files("cli-contracts", "insertion-backend", &["config.toml"]);
    let config_path = root.join("config.toml");
    std::fs::write(&config_path, "[daemon]\ninsertion_backend = 'x11'\n").unwrap();
    let output = isolated_parakit(&root)
        .env("PARAKIT_CONFIG_PATH", config_path)
        .args(["config", "show"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("    insertion_backend: x11"));
}
