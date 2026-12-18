//! Process-level CLI contract tests that cannot be covered through clap's
//! pure parser alone.

use std::path::Path;
use std::process::Command;

#[allow(dead_code)]
mod common;
use common::{isolated_parakit, isolated_parakit_from};

#[cfg(unix)]
fn isolated_runtime_dir(root: &Path) -> std::path::PathBuf {
    if cfg!(target_os = "linux") {
        root.join("runtime/parakit")
    } else {
        root.join("cache/parakit/run")
    }
}

fn isolated_parakit_with_empty_config(name: &str) -> Command {
    let root = common::fixture_root("cli-contracts", name);
    std::fs::create_dir_all(&root).expect("fixture root should be created");
    let config = root.join("config.toml");
    std::fs::write(&config, "").expect("empty config fixture should be written");

    let mut command = isolated_parakit(&root);
    command.arg("--config").arg(config);
    command
}

#[test]
fn model_help_shows_preset_alias_and_groups_start_controls_in_long_help() {
    let root = common::fixture_root("cli-contracts", "model-help");
    for flag in ["-h", "--help"] {
        let model_help = |command: &str| {
            let output = isolated_parakit(&root)
                .args([command, flag])
                .output()
                .unwrap();
            assert!(output.status.success(), "{command} {flag}: {output:?}");
            assert!(output.stderr.is_empty(), "{command} {flag}: {output:?}");
            let help = String::from_utf8(output.stdout).unwrap();
            assert!(
                help.contains("--model-preset <MODEL_PRESET>"),
                "{command} {flag}: {help}"
            );
            assert!(help.contains("--preset"), "{command} {flag}: {help}");
            help
        };
        model_help("fetch");
        let help = model_help("start");
        assert!(help.contains("--no-sounds"), "{flag}: {help}");
        assert_eq!(
            help.contains("daemon.sounds = true"),
            flag == "--help",
            "{flag}: {help}"
        );
        assert!(help.contains("--language <LANGUAGE>"), "{flag}: {help}");
        assert!(!help.contains("--qwen-language"), "{flag}: {help}");
        assert!(!help.contains("--cohere-language"), "{flag}: {help}");
        let model_specific = help
            .split_once("Model-specific options:")
            .map(|(_, section)| section);
        if flag == "--help" {
            let section = model_specific.expect("long help should group model-specific options");
            assert!(section.contains("--qwen-max-new-tokens"), "{section}");
            assert!(section.contains("--cohere-transcript-mode"), "{section}");
        } else {
            assert!(model_specific.is_none(), "{help}");
            assert!(!help.contains("--qwen-max-new-tokens"), "{help}");
            assert!(!help.contains("--cohere-transcript-mode"), "{help}");
        }
    }
}

#[test]
fn removed_language_flags_point_to_the_shared_flag() {
    for flag in ["--qwen-language", "--cohere-language"] {
        let output = isolated_parakit_with_empty_config("removed-language-flags")
            .args(["start", flag, "en"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{flag}: {output:?}");
        assert!(output.stdout.is_empty(), "{flag}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(flag), "{stderr}");
        assert!(stderr.contains("--language"), "{stderr}");
    }
}

#[test]
fn version_output_identifies_the_cli_binary_without_loading_config() {
    let root = common::fixture_root_with_files("cli-contracts", "cli-version", &["config.toml"]);
    let config = root.join("config.toml");
    std::fs::write(&config, "invalid = [").unwrap();
    // The Windows daemon uses a per-user named pipe, outside the fixture runtime.
    let flags = if cfg!(unix) {
        &["-V", "--version"][..]
    } else {
        &["-V"][..]
    };
    for flag in flags {
        let output = isolated_parakit(&root)
            .arg("--config")
            .arg(&config)
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            text,
            format!("parakit {} (CLI binary)\n", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[cfg(unix)]
#[test]
fn status_distinguishes_cli_daemon_and_unreported_versions() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let cli_version = env!("CARGO_PKG_VERSION");
    let cli_cleaner = parakit::rules::CLEANER_VERSION;
    for (name, version, cleaner, differs) in [
        ("matching", Some(cli_version), Some(cli_cleaner), false),
        ("old-package", Some("0.5.3"), Some(32), true),
        (
            "old-cleaner",
            Some(cli_version),
            Some(cli_cleaner - 1),
            true,
        ),
        ("legacy", None, None, false),
    ] {
        for flags in [
            &["status"][..],
            &["--verbose", "status"],
            &["--quiet", "status"],
            &["--version"],
        ] {
            let root = common::fixture_root("cli-contracts", &format!("status-version-{name}"));
            let runtime = isolated_runtime_dir(&root);
            std::fs::create_dir_all(&runtime).unwrap();
            let listener = UnixListener::bind(runtime.join("control.sock")).unwrap();
            listener.set_nonblocking(true).unwrap();
            let mut status =
                serde_json::json!({"phase":"idle","last_transcript_len":42,"detail":null});
            if let Some(version) = version {
                status["parakit_version"] = version.into();
            }
            if let Some(cleaner) = cleaner {
                status["cleaner_version"] = cleaner.into();
            }
            let response = serde_json::json!({"status":status}).to_string();
            let server = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "status client did not connect");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("status endpoint failed: {error}"),
                    }
                };
                // An accepted socket can inherit the listener's non-blocking mode (it does
                // on macOS), and the read must wait for the client's request.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                assert_eq!(request, "\"status\"\n");
                writeln!(stream, "{response}").unwrap();
            });
            let output = isolated_parakit(&root).args(flags).output().unwrap();
            server.join().unwrap();
            assert!(output.status.success(), "{name}/{flags:?}: {output:?}");
            assert!(output.stderr.is_empty());
            let text = String::from_utf8(output.stdout).unwrap();
            if flags == ["--version"] {
                assert_eq!(text, format!("parakit {cli_version} (CLI binary)\nRun `parakit status` to compare with the running daemon.\n"));
                continue;
            }
            if flags.contains(&"--quiet") {
                assert!(text.is_empty(), "{text}");
                continue;
            }
            assert!(
                text.starts_with("parakit: idle\nlast transcript: 42 bytes\n"),
                "{text}"
            );
            assert!(
                text.contains(&format!(
                    "CLI version: {cli_version} (cleaner {cli_cleaner})"
                )),
                "{text}"
            );
            if let Some(version) = version {
                assert!(
                    text.contains(&format!(
                        "daemon version: {version} (cleaner {})",
                        cleaner.unwrap()
                    )),
                    "{text}"
                );
            } else {
                assert!(text.contains("daemon version: unreported"), "{text}");
                assert!(
                    text.contains("For upgrades, run `parakit stop` before installing"),
                    "{text}"
                );
            }
            assert_eq!(
                text.contains("CLI and daemon versions differ"),
                differs,
                "{text}"
            );
            if differs {
                assert!(text.contains("Run `parakit stop` and start the new binary"));
                assert!(text.contains("For Windows bundles, run `parakit stop` before installing"));
            }
        }
    }
}

#[cfg(all(target_os = "linux", feature = "ibus"))]
#[test]
fn ibus_helper_rejects_arguments_before_connecting_to_the_bus() {
    for argument in ["--help", "--version", "unexpected"] {
        let output = Command::new(env!("CARGO_BIN_EXE_parakit-ibus"))
            .arg(argument)
            .env("IBUS_ADDRESS", "unix:path=/nonexistent-parakit-test-bus")
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent-parakit-test-bus",
            )
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "Usage: parakit-ibus\nIBus launches this engine without arguments.\n"
        );
    }
}

#[test]
fn user_rule_errors_preserve_config_validation_order_and_rule_context() {
    let rules = "[[rules.user]]\nname = 'valid'\npattern = 'ok'\nreplacement = 'yes'\n\n\
        [[rules.user]]\nname = 'broken'\npattern = '('\nreplacement = 'no'\n";
    let root = common::fixture_root_with_files("cli-contracts", "rule-errors", &["config.toml"]);
    let config = root.join("config.toml");
    for prefix in ["", "[daemon]\ntranscript_history = 101\n"] {
        std::fs::write(&config, format!("{prefix}{rules}")).unwrap();
        let output = isolated_parakit(&root)
            .arg("--config")
            .arg(&config)
            .args(["config", "show"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(&config.display().to_string()), "{error}");
        assert!(!error.contains("TOML parse error"), "{error}");
        if prefix.is_empty() {
            assert!(
                error.contains("user rule 'broken' has invalid regex"),
                "{error}"
            );
        } else {
            assert!(
                error.contains("daemon.transcript_history must be between"),
                "{error}"
            );
            assert!(!error.contains("invalid regex"), "{error}");
        }
    }
}

#[test]
fn simulated_ptt_rejects_missing_model_before_loading_output() {
    for quiet in [false, true] {
        let mut command = isolated_parakit_with_empty_config(if quiet {
            "missing-simulated-model-quiet"
        } else {
            "missing-simulated-model"
        });
        if quiet {
            command.arg("--quiet");
        }
        let output = command
            .args([
                "start",
                "--model",
                "target/tmp/nonexistent-model-for-ptt-canary.gguf",
                "--simulate-ptt-audio",
                "vendor/CrispASR/bindings/go/samples/jfk.wav",
            ])
            .output()
            .expect("parakit should run");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("model path is not a file"), "{stderr}");
        assert!(!stderr.contains("gguf_init"), "{stderr}");
    }
}

#[test]
fn simulated_ptt_validates_rule_names_before_audio_or_model_loading() {
    for (name, selection) in [
        ("invalid-simulated-rule", &[][..]),
        (
            "invalid-simulated-rule-cohere",
            &[
                "--model-preset",
                "cohere-transcribe-2-nano",
                "--no-cleaning",
            ][..],
        ),
    ] {
        let output = isolated_parakit_with_empty_config(name)
            .args([
                "start",
                "--disable-rule",
                "typo",
                "--simulate-ptt-audio",
                "target/tmp/nonexistent-audio.wav",
            ])
            .args(selection)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        assert!(output.stdout.is_empty(), "{name}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("no rule named 'typo'"), "{name}: {stderr}");
    }
}

#[test]
fn broken_config_does_not_block_documented_control_and_repair_commands() {
    let root = common::fixture_root("cli-contracts", "broken-config-control");
    std::fs::create_dir_all(root.join("parakit")).unwrap();
    let root = root.canonicalize().unwrap();
    let config = root.join("parakit/config.toml");
    std::fs::write(&config, "not = [valid").expect("broken config fixture should be written");

    let commands: &[&[&str]] = &[
        &["fetch", "not-a-repo-or-url"],
        &["cache", "dir"],
        &["cache", "list"],
        &["config", "path"],
        &["config", "init"],
        &["config", "edit"],
        // Only Unix can isolate the user's control endpoint.
        #[cfg(unix)]
        &["status"],
        #[cfg(unix)]
        &["stop"],
        #[cfg(unix)]
        &["copy-last"],
        #[cfg(unix)]
        &["history"],
        #[cfg(unix)]
        &["test-paste", "test"],
    ];
    for &args in commands {
        let mut command = isolated_parakit(&root);
        match args[0] {
            "config" => {
                command.arg("--config").arg(&config);
            }
            "cache" | "fetch" => {
                command.arg("--models-dir").arg(root.join("models"));
            }
            _ => {}
        }
        let output = command
            .args(args)
            .env("XDG_CONFIG_HOME", &root)
            .env_remove("VISUAL")
            .env_remove("EDITOR")
            .output()
            .expect("parakit should run");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains("failed to parse config")
                && !stderr.contains("failed to read config")
                && !stderr.contains("only applies to"),
            "{args:?} unexpectedly loaded the broken config: {stderr}"
        );
    }
}

#[test]
fn missing_config_override_fails_reads_but_not_path_or_init() {
    let root = common::fixture_root("cli-contracts", "missing-config-override");
    std::fs::create_dir_all(&root).expect("fixture root should be created");
    let config = root.join("typo.toml");

    // Commands that read the config refuse a mistyped override instead of
    // silently running on defaults.
    for args in [
        &["rules", "list"][..],
        &["config", "show"][..],
        &["doctor"][..],
    ] {
        let output = isolated_parakit(&root)
            .args(args)
            .arg("--config")
            .arg(&config)
            .output()
            .expect("parakit should run");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} succeeded: {stderr}");
        assert!(
            stderr.contains("--config names") && stderr.contains("does not exist"),
            "{args:?}: {stderr}"
        );
    }

    // The repair path still works: `config path` names the file and
    // `config init` creates it, after which reads succeed.
    for args in [
        &["config", "path"][..],
        &["config", "init"][..],
        &["rules", "list"][..],
    ] {
        let output = isolated_parakit(&root)
            .args(args)
            .arg("--config")
            .arg(&config)
            .output()
            .expect("parakit should run");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(
        config.is_file(),
        "config init should create the override file"
    );
}

#[test]
fn quiet_path_commands_still_report_resolution_and_parse_errors() {
    let root = common::fixture_root("cli-contracts", "quiet-path-errors");
    std::fs::create_dir_all(&root).expect("fixture root should be created");
    let broken_config = root.join("broken.toml");
    std::fs::write(&broken_config, "not = [valid").expect("write broken config fixture");

    let empty = Path::new("");
    let cases = [
        (["config", "path"], "--config", empty, "--config"),
        (["cache", "dir"], "--models-dir", empty, "--models-dir"),
        (["cache", "list"], "--models-dir", empty, "--models-dir"),
        (["cache", "dir"], "--config", &broken_config, "only applies"),
        (["rules", "list"], "--models-dir", &root, "only applies"),
        (
            ["config", "show"],
            "--config",
            broken_config.as_path(),
            "failed to parse config file",
        ),
        (["config", "show"], "--config", empty, "--config"),
    ];

    for (args, flag, path, expected_error) in cases {
        let output = isolated_parakit(&root)
            .arg("--quiet")
            .args(args)
            .arg(flag)
            .arg(path)
            .output()
            .expect("parakit should run");
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected_error), "{args:?}: {stderr}");
    }
}

#[test]
fn quiet_rules_list_still_validates_disabled_rule_names() {
    for (name, expected) in [
        ("typo", "no rule named 'typo'"),
        ("spoken-version-numbers", "renamed to 'spoken-versions'"),
        ("numeric-point-suffixes", "renamed to 'spoken-versions'"),
        ("compact-version-prefix", "renamed to 'spoken-versions'"),
        (
            "compact-short-identifier",
            "renamed to 'numeric-identifiers'",
        ),
        ("compact-parameter-counts", "renamed to 'size-suffixes'"),
        ("numeric-magnitude-suffixes", "renamed to 'size-suffixes'"),
        (
            "numeric-identifier-groups",
            "was removed; digit groups remain separate",
        ),
    ] {
        let output = isolated_parakit_with_empty_config("quiet-rules-validation")
            .args(["--quiet", "rules", "list", "--disable-rule", name])
            .output()
            .expect("parakit should run");

        assert!(!output.status.success(), "{name}");
        assert!(output.stdout.is_empty(), "{name}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(name) && stderr.contains(expected),
            "{stderr}"
        );
        if name != "typo" {
            assert!(stderr.contains("docs/cleaning-rules.md"), "{stderr}");
        }
    }
}

#[test]
fn cache_list_includes_uppercase_gguf_extensions() {
    let root = common::fixture_root("cli-contracts", "uppercase-gguf-cache");
    let models = root.join("models");
    std::fs::create_dir_all(&models).expect("models directory should be created");
    std::fs::write(models.join("MODEL.GGUF"), b"").expect("model fixture should be written");

    let output = isolated_parakit(&root)
        .args(["cache", "list"])
        .arg("--models-dir")
        .arg(&models)
        .output()
        .expect("parakit should run");

    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("MODEL.GGUF"), "{stdout}");
    assert!(!stdout.contains("models: none"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn daemon_only_commands_report_an_absent_daemon_cleanly() {
    let root = common::fixture_root("cli-contracts", "absent-daemon");
    let restart_path_error = "parakit: error: `parakit restart` reuses the original paths. \
        To change --config or --models-dir, run `parakit stop`, then `parakit start` with the new options\n";

    let cases: &[(&[&str], i32, &str, &str)] = &[
        (&["status"], 0, "parakit: not running\n", ""),
        (&["stop"], 0, "parakit: not running; nothing to stop\n", ""),
        (
            &["--config", "other.toml", "restart"],
            1,
            "",
            restart_path_error,
        ),
        (
            &["restart", "--models-dir", "other"],
            1,
            "",
            restart_path_error,
        ),
        (
            &["history"],
            1,
            "",
            "parakit: error: daemon is not running; start it with `parakit start` first\n",
        ),
        (
            &["history", "--text", "1"],
            1,
            "",
            "parakit: error: daemon is not running; start it with `parakit start` first\n",
        ),
        (
            &["copy-last"],
            1,
            "",
            "parakit: error: daemon is not running; start it with `parakit start` first\n",
        ),
        (
            &["test-paste", "test"],
            1,
            "",
            "parakit: error: daemon is not running; start it with `parakit start` first\n",
        ),
        (&["--quiet", "status"], 0, "", ""),
        (&["--quiet", "stop"], 0, "", ""),
    ];

    for (args, expected_code, expected_stdout, expected_stderr) in cases {
        let output = isolated_parakit(&root)
            .args(*args)
            .output()
            .expect("parakit should run");

        assert_eq!(output.status.code(), Some(*expected_code), "{args:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), *expected_stdout);
        assert_eq!(String::from_utf8_lossy(&output.stderr), *expected_stderr);
    }

    assert!(!root.join("runtime").exists());
    assert!(!root.join("cache").exists());
}

#[cfg(unix)]
fn spawn_stop_with_held_lock(
    name: &str,
) -> (std::path::PathBuf, std::fs::File, std::process::Child) {
    let root = common::fixture_root("cli-contracts", name);
    let runtime = isolated_runtime_dir(&root);
    std::fs::create_dir_all(&runtime).unwrap();
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(runtime.join("parakit.lock"))
        .unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();
    let stop = isolated_parakit(&root)
        .arg("stop")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    (runtime, lock, stop)
}

#[cfg(unix)]
#[test]
fn stop_waits_for_shutdown_after_the_control_endpoint_disappears() {
    let (_, lock, mut stop) = spawn_stop_with_held_lock("stopping-daemon");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(
        stop.try_wait().unwrap().is_none(),
        "stop must wait for the held lock"
    );
    drop(lock);
    let output = stop.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"stopped\n");
    assert!(output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn stop_reaches_a_daemon_that_exposes_control_after_the_request_starts() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let (runtime, lock, mut stop) = spawn_stop_with_held_lock("stop-during-startup");
    std::thread::sleep(Duration::from_secs(1));
    assert!(stop.try_wait().unwrap().is_none());

    let listener = UnixListener::bind(runtime.join("control.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut delivered = false;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                assert_eq!(request, "\"stop\"\n");
                stream
                    .write_all(b"{\"ok\":{\"message\":\"stopping\"}}\n")
                    .unwrap();
                delivered = true;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("test control endpoint failed: {error}"),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if delivered {
        // Acknowledgement must end transport retries, not the shutdown wait.
        std::thread::sleep(Duration::from_millis(5050));
        assert!(stop.try_wait().unwrap().is_none());
        assert!(matches!(
            listener.accept(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
        ));
    }
    drop(lock);
    let output = stop.wait_with_output().unwrap();
    assert!(
        delivered,
        "stop never reached the starting daemon: {output:?}"
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"stopped\n");
    assert!(output.stderr.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires an X11 desktop and microphone; opens a passive test daemon without recording"]
fn daemon_control_remains_available_during_model_download() {
    use anyhow::{bail, ensure, Result};
    use std::time::{Duration, Instant};

    let root = common::fixture_root("cli-contracts", "startup-control");
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("config.toml");
    std::fs::write(&config, "").unwrap();
    let stderr_path = root.join("startup.err");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut daemon = isolated_parakit(&root)
        .args([
            "--verbose",
            "start",
            "--hotkey-backend",
            "x11-listen",
            "--no-sounds",
            "--no-cleaning",
            "--device",
            "cpu",
        ])
        .arg("--config")
        .arg(&config)
        .arg("--models-dir")
        .arg(root.join("models"))
        .env(
            "HF_ENDPOINT",
            format!("http://{}", listener.local_addr().unwrap()),
        )
        .env_remove("HF_TOKEN")
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&stderr_path).unwrap())
        .spawn()
        .unwrap();

    let result = (|| -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let _download = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            if let Some(status) = daemon.try_wait()? {
                bail!(
                    "startup exited {status}: {}",
                    std::fs::read_to_string(&stderr_path)?
                );
            }
            ensure!(
                Instant::now() < deadline,
                "startup never requested the model"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        // The local server deliberately withholds its response, exercising the
        // real startup path without downloading a model or entering the hotkey loop.
        let requested = isolated_parakit(&root)
            .args(["--quiet", "start", "--quantize", "q6_k"])
            .output()?;
        ensure!(
            requested.status.success() && requested.stdout.is_empty(),
            "{requested:?}"
        );
        ensure!(
            String::from_utf8_lossy(&requested.stderr).contains("options were not applied"),
            "{requested:?}"
        );
        for (args, expected) in [
            (&["status"][..], "parakit: preparing model"),
            (&["start"][..], "parakit: already running"),
            (&["stop"][..], "stopped"),
        ] {
            let output = isolated_parakit(&root).args(args).output()?;
            ensure!(output.status.success(), "{args:?}: {output:?}");
            ensure!(
                String::from_utf8_lossy(&output.stdout).contains(expected),
                "{args:?}: {output:?}"
            );
            ensure!(output.stderr.is_empty(), "{args:?}: {output:?}");
        }
        ensure!(daemon.wait()?.success(), "test daemon failed during stop");
        Ok(())
    })();
    // Clean up only the test-owned process if any assertion or startup check failed.
    let _ = daemon.kill();
    let _ = daemon.wait();
    result.unwrap();
}

#[test]
fn closed_stdout_ends_output_commands_quietly() {
    let root = common::fixture_root_with_files("cli-contracts", "closed-stdout", &["config.toml"]);
    let commands: &[&[&str]] = &[
        &["config", "show"],
        &["cache", "list"],
        &["rules", "list"],
        &["rules", "test", "So, um, the cat ran."],
        &["status"],
    ];
    for args in commands {
        // A reader that already went away, as after `parakit status | head -1`.
        let (reader, writer) = std::io::pipe().expect("pipe should open");
        drop(reader);
        let mut command = isolated_parakit(&root);
        if args[0] == "cache" {
            command.arg("--models-dir").arg(root.join("models"));
        } else if args[0] != "status" {
            command.arg("--config").arg(root.join("config.toml"));
        }
        let output = command
            .args(*args)
            .stdout(writer)
            .output()
            .expect("parakit should run");

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{args:?} exited with {}: {stderr}",
            output.status
        );
        assert!(stderr.is_empty(), "{args:?} wrote to stderr: {stderr}");
    }
}

#[test]
fn replacement_reports_startup_errors_through_preflight() {
    use std::io::Read;

    let root =
        common::fixture_root_with_files("cli-contracts", "restart-preflight", &["config.toml"])
            .canonicalize()
            .unwrap();
    std::fs::write(root.join("invalid.gguf"), b"invalid").unwrap();
    const Q6_CONFIG: &str = "[daemon]\nmodel_preset = 'parakeet-ultra'\nquantize = 'q6_k'\n";
    let missing_quantizer = format!(
        "crispasr-quantize{} was not found as an executable beside Parakit or on PATH",
        std::env::consts::EXE_SUFFIX,
    );
    const GPU_CONFIG: &str = "[daemon]\ndevice = 'gpu'\n";
    const INVALID_MODEL: &str = "[daemon]\nmodel = 'invalid.gguf'\n";
    #[cfg(feature = "bundled")]
    const NO_GPU: &str = "ggml reports no GPU or iGPU devices";
    let cases: &[(&str, &[&str], &str, &str)] = &[
        (Q6_CONFIG, &[], "x11", &missing_quantizer),
        ("[daemon", &[], "x11", "failed to parse config file"),
        (
            "[daemon]\n",
            &[
                "--language",
                " English ",
                "--model",
                "missing relative model.gguf",
            ],
            "x11",
            "model path is not a file",
        ),
        (INVALID_MODEL, &[], "x11", "failed to detect backend"),
        (
            "[daemon]\n",
            &["--model", "invalid.gguf", "--language", "en"],
            "x11",
            "failed to detect backend",
        ),
        (
            "[daemon]\n",
            &["--language", "en-US"],
            "x11",
            "unknown language",
        ),
        (
            "[daemon]\n",
            &["--disable-rule", "removed-user-rule"],
            "x11",
            "no rule named 'removed-user-rule'",
        ),
        #[cfg(target_os = "linux")]
        (
            "[daemon]\npaste_mode = 'direct'\ninsertion_backend = 'ibus'\n",
            &[],
            "x11",
            "direct paste mode conflicts with the IBus insertion backend",
        ),
        #[cfg(target_os = "linux")]
        (
            "[daemon]\ninsertion_backend = 'ibus'\n",
            &["--hotkey-backend", "x11-global-hotkey"],
            "x11",
            "IBus insertion requires the IBus hotkey backend",
        ),
        #[cfg(target_os = "linux")]
        (
            "[hotkey]\nbackend = 'x11-global-hotkey'\n",
            &[],
            "wayland",
            "X11 desktop automation is unsupported on Wayland sessions",
        ),
        #[cfg(target_os = "linux")]
        (
            "[hotkey]\nbackend = 'evdev-proxy-experimental'\n",
            &[],
            "wayland",
            "X11 desktop automation is unsupported on Wayland sessions",
        ),
        #[cfg(all(target_os = "linux", feature = "ibus"))]
        (
            "[daemon]\npaste_mode = 'direct'\n",
            &["--hotkey-backend", "ibus"],
            "wayland",
            "X11 desktop automation is unsupported on Wayland sessions",
        ),
        #[cfg(all(target_os = "linux", feature = "ibus"))]
        (
            "[hotkey]\nbackend = 'x11-global-hotkey'\n",
            &["--hotkey-backend", "ibus", "--model", "missing.gguf"],
            "wayland",
            "model path is not a file",
        ),
        #[cfg(all(target_os = "linux", feature = "ibus"))]
        (
            "[hotkey]\nbackend = 'ibus'\n",
            &[],
            "wayland",
            "IBus private bus unavailable",
        ),
        #[cfg(all(target_os = "linux", not(feature = "ibus")))]
        (
            "[hotkey]\nbackend = 'ibus'\n",
            &[],
            "x11",
            "this build has no IBus support",
        ),
        #[cfg(feature = "bundled")]
        (GPU_CONFIG, &[], "x11", NO_GPU),
    ];
    let (exe, path) =
        common::copy_without_quantizer(&root, Path::new(env!("CARGO_BIN_EXE_parakit")));
    let command = |session, replacement| {
        let mut command = isolated_parakit_from(&root, &exe);
        if replacement {
            command.arg("--restart-preflight");
        }
        command
            .current_dir(&root)
            .env("PATH", &path)
            .args(["--config", "config.toml", "--models-dir", "models"])
            .env("XDG_SESSION_TYPE", session)
            .env("DISPLAY", ":99")
            .env(
                "IBUS_ADDRESS",
                format!("unix:path={}", root.join("ibus").display()),
            );
        command
    };
    for &(config, args, session, expected) in cases {
        #[cfg(feature = "bundled")]
        if config == GPU_CONFIG && parakit::inference::gpu::has_gpu_device() {
            continue;
        }
        std::fs::write(root.join("config.toml"), config).unwrap();
        let (mut reader, writer) = std::io::pipe().unwrap();
        let output = command(session, true)
            .arg("start")
            .args(args)
            .stdin(writer)
            .output()
            .unwrap();
        let mut reply = String::new();
        reader.read_to_string(&mut reply).unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
        let failure = reply["Failed"].as_str().unwrap();
        assert!(failure.contains(expected), "{failure}");
        if [Q6_CONFIG, GPU_CONFIG, INVALID_MODEL].contains(&config) {
            let doctor = command(session, false).arg("doctor").output().unwrap();
            assert_eq!(doctor.status.code(), Some(1), "{doctor:?}");
            let stdout = String::from_utf8_lossy(&doctor.stdout);
            let failed = stdout
                .lines()
                .find(|line| line.starts_with("  model/device FAIL"));
            assert!(failed.unwrap_or_default().contains(expected), "{stdout}");
        }
    }
    assert!(!root.join("models").exists());
    #[cfg(unix)]
    assert!(!isolated_runtime_dir(&root).exists());
    std::fs::remove_dir_all(root.join("bin")).unwrap();
}
