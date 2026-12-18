//! The normal/quiet/verbose boundary for everyday dictation output.

use super::*;

fn test_mic() -> MicInfo {
    MicInfo {
        name: "test microphone".into(),
        input_rate: 16_000,
        channels: 1,
        sample_format: "f32".into(),
        source_id: None,
        resampling: false,
        config_note: None,
    }
}

fn show_test_banner(log: &Logger, mic: &MicInfo) {
    let daemon = DaemonInfo {
        pid: std::process::id(),
        model_name: "test.gguf".into(),
        model_preset: None,
        controls: Default::default(),
        dtype: "Q8_0".into(),
        mic_summary: mic.summary(),
        cleaning_summary: "off".into(),
        sounds_on: false,
        log_summary: None,
        threads: 1,
        backend: "test".into(),
        device: "cpu".into(),
        paste_mode: "standard",
        hotkey_backend_label: None,
    };
    log.banner(BannerInfo {
        daemon: &daemon,
        model_path: Path::new("target/tmp/test.gguf"),
        mic,
        insertion: "off".into(),
    });
}

#[test]
fn everyday_output_shows_comparison_but_reserves_timings_for_verbose() {
    const LEVEL: &str = "PARAKIT_LOGGING_OUTPUT_TEST_LEVEL";
    if let Ok(level) = std::env::var(LEVEL) {
        let level = match level.as_str() {
            "quiet" => LogLevel::Quiet,
            "verbose" => LogLevel::Verbose,
            _ => LogLevel::Normal,
        };
        let log = Logger::new(level);
        show_test_banner(&log, &test_mic());
        log.ready(false);
        log.transcribing(1.0, 2.0);
        log.transcript("um hello", "Hello", Duration::from_millis(1250));
        log.transcript("unchanged", "unchanged", Duration::from_millis(750));
        return;
    }
    let test =
        "daemon::logging::tests::everyday_output_shows_comparison_but_reserves_timings_for_verbose";
    for level in ["quiet", "normal", "verbose"] {
        let output = crate::test_support::exact_test_command(test)
            .env(LEVEL, level)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let visible = usize::from(level != "quiet");
        let heading = format!("parakit {}", build_info::PACKAGE_VERSION);
        assert_eq!(
            text.lines().filter(|line| *line == heading).count(),
            visible,
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("test.gguf"),
            level != "quiet",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("  backend:"),
            level == "verbose",
            "{level}: {text}"
        );
        assert_eq!(
            text.matches("Clean:").count(),
            2 * visible,
            "{level}: {text}"
        );
        assert_eq!(text.matches("Raw:").count(), visible, "{level}: {text}");
        assert_eq!(
            text.contains("Raw:    um hello"),
            level != "quiet",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("Clean:  Hello"),
            level != "quiet",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("Clean: unchanged"),
            level != "quiet",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("1250ms"),
            level == "verbose",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("750ms"),
            level == "verbose",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("wall)"),
            level == "verbose",
            "{level}: {text}"
        );
        assert_eq!(
            text.contains("Ctrl+C to stop"),
            level != "quiet",
            "{level}: {text}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn closed_terminal_does_not_stop_runtime_logging() {
    const CHILD: &str = "PARAKIT_CLOSED_TERMINAL_LOGGER_CHILD";
    if std::env::var_os(CHILD).is_some() {
        crate::test_support::disconnect_test_terminal();
        std::thread::spawn(|| {
            let mic = test_mic();
            for level in [LogLevel::Quiet, LogLevel::Normal, LogLevel::Verbose] {
                let log = Logger::new(level);
                log.warn("focus changed before insertion");
                log.error("model reload failed");
                log.line("continuing dictation");
                log.verbose("diagnostic");
                show_test_banner(&log, &mic);
                log.ready(false);
                log.mic_changed(&mic);
                log.transcribing(1.0, 1.0);
                log.transcript("first", "First", Duration::ZERO);
                log.transcript("next dictation", "next dictation", Duration::ZERO);
            }
        })
        .join()
        .expect("terminal write failures must not kill the worker");
        // The test harness itself prints through panicking std macros.
        std::process::exit(0);
    }

    let status = crate::test_support::exact_test_command(
        "daemon::logging::tests::closed_terminal_does_not_stop_runtime_logging",
    )
    .arg("--quiet")
    .env(CHILD, "1")
    .output()
    .unwrap()
    .status;
    assert!(status.success(), "closed-terminal worker exited: {status}");
}
