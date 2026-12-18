//! Fresh-profile acquisition and configuration behavior through the real CLI.

use std::path::Path;
use std::process::Command;

#[allow(dead_code)]
mod common;

fn fresh_parakit(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_parakit"));
    command.args(args);
    if args.first() != Some(&"config") {
        command.arg("--models-dir").arg(root.join("models"));
    }
    command
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env_remove("HF_TOKEN")
        .env("HF_ENDPOINT", "http://127.0.0.1:1");
    command
}

#[cfg(unix)]
#[test]
fn replacement_attempts_a_desktop_notification_only_after_preflight_passes() {
    use std::io::Read;

    let root = common::fixture_root_with_files("first-run", "restart-notification", &["blocked"])
        .canonicalize()
        .unwrap();
    let config = root.join("config.toml");
    for (replacement, valid) in [(false, true), (true, false), (true, true)] {
        std::fs::write(&config, if valid { "" } else { "[daemon" }).unwrap();
        let (mut reply, writer) = std::io::pipe().unwrap();
        let args: &[&str] = if replacement {
            &["--restart-preflight", "start"]
        } else {
            &["start"]
        };
        let mut cmd = fresh_parakit(&root, args);
        cmd.arg("--config")
            .arg(&config)
            .env("XDG_SESSION_TYPE", "x11")
            .env("DISPLAY", ":99")
            // A regular file in the lock path fails startup after the checks.
            .env("XDG_RUNTIME_DIR", root.join("blocked"))
            .env("XDG_CACHE_HOME", root.join("blocked"))
            // Make delivery fail without contacting the user's desktop on Linux or macOS.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
            .env("PATH", &root);
        let output = cmd.stdin(writer).output().unwrap();
        drop(cmd); // Close the parent's copy of the preflight writer.
        let mut response = String::new();
        reply.read_to_string(&mut response).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        if valid {
            assert!(stderr.contains("create daemon lock dir"), "{stderr}");
        } else {
            assert!(
                response.contains("failed to parse config file"),
                "{response}"
            );
        }
        if replacement && valid {
            assert_eq!(response.trim(), r#""Ready""#);
        }
        assert_eq!(
            stderr.contains("desktop notification failed:"),
            replacement && valid,
            "{stderr}"
        );
    }
}

#[test]
fn cached_fetch_confirms_success_and_prints_an_exact_start_command_offline() {
    use parakit::fetch::preset_cache_path;
    use parakit::models::ModelPreset;

    let root = common::fixture_root_with_files(
        "first-run",
        "cached fetch",
        &["models/parakeet-tdt-0.6b-v3-Q8_0.gguf"],
    );
    let models = root.join("models");
    let start_command = |preset: &str| {
        format!(
            "parakit start --model-preset {preset} --quantize q8_0 --models-dir='{}'",
            models.display()
        )
    };
    let nano = preset_cache_path(&models, ModelPreset::CohereTranscribe2Nano);
    let ultra = preset_cache_path(&models, ModelPreset::ParakeetUltra);
    common::touch(&nano);
    common::touch(&ultra);
    for _ in 0..2 {
        let output = fresh_parakit(&root, &["fetch"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        #[cfg(windows)]
        {
            assert_eq!(text.lines().count(), 3, "{text}");
            assert!(text.contains("run in PowerShell:"), "{text}");
            assert!(text.contains(&format!(
                "run in Command Prompt: `parakit start --model-preset cohere-transcribe-2-nano --quantize q8_0 --models-dir=\"{}\"`",
                models.display()
            )), "{text}");
        }
        #[cfg(not(windows))]
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains("model ready: cohere-transcribe-2-nano-q8_0.gguf"));
        assert!(
            text.contains(&start_command("cohere-transcribe-2-nano")),
            "{text}"
        );
        assert!(!text.contains("downloading") && !text.contains("config.toml"));
    }
    let quiet = fresh_parakit(&root, &["fetch", "--quiet"])
        .output()
        .unwrap();
    assert!(quiet.status.success() && quiet.stdout.is_empty() && quiet.stderr.is_empty());
    let rebuilt = fresh_parakit(&root, &["fetch", "--from-source"])
        .output()
        .unwrap();
    assert!(
        rebuilt.status.success() && rebuilt.stderr.is_empty(),
        "{rebuilt:?}"
    );
    assert!(String::from_utf8_lossy(&rebuilt.stdout)
        .contains(&start_command("cohere-transcribe-2-nano")));
    #[cfg(windows)]
    {
        use parakit::fetch::{F16_FILENAME, NEMO_FILENAME};
        use std::os::windows::fs::OpenOptionsExt;

        let v3_f16 = models.join(F16_FILENAME);
        common::touch(&v3_f16);
        for (preset, input) in [
            (
                "parakeet-ultra",
                ultra.with_file_name("parakeet-ultra-f16.gguf"),
            ),
            ("parakeet-v3", models.join(NEMO_FILENAME)),
        ] {
            common::touch(&input);
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ, without FILE_SHARE_DELETE
                .open(&input)
                .unwrap();
            let fetch = || {
                fresh_parakit(&root, &["fetch", "--from-source", "--model-preset", preset])
                    .output()
                    .unwrap()
            };
            let blocked = fetch();
            assert!(blocked.status.success(), "{blocked:?}");
            assert!(String::from_utf8_lossy(&blocked.stdout).contains("model ready:"));
            assert!(
                String::from_utf8_lossy(&blocked.stderr).contains("temporary input cleanup failed")
            );
            assert!(input.is_file());
            if preset == "parakeet-v3" {
                assert!(
                    !v3_f16.exists(),
                    "the other intermediate can still be removed"
                );
            }
            drop(held);
            let retry = fetch();
            assert!(
                retry.status.success() && retry.stderr.is_empty(),
                "{retry:?}"
            );
            assert!(!input.exists());
        }
    }
    for preset in ["parakeet-v3", "parakeet-ultra"] {
        let output = fresh_parakit(&root, &["fetch", "--model-preset", preset])
            .output()
            .unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(&start_command(preset)));
    }
    let cache = fresh_parakit(&root, &["cache", "list"]).output().unwrap();
    assert!(
        cache.status.success() && cache.stderr.is_empty(),
        "{cache:?}"
    );
    let cache_text = String::from_utf8_lossy(&cache.stdout);
    assert!(
        cache_text.contains("cohere-transcribe-2-nano-q8_0.gguf default:"),
        "{cache_text}"
    );
    assert!(
        cache_text.contains("parakeet-tdt-0.6b-v3-Q8_0.gguf:")
            && cache_text.contains("parakeet-ultra-q8_0.gguf:"),
        "{cache_text}"
    );
}

#[test]
fn cache_list_reports_a_file_in_place_of_the_cache_directory() {
    let root = common::fixture_root_with_files("first-run", "cache-path-file", &["models"]);
    for args in [&["cache"][..], &["cache", "list", "--quiet"]] {
        let output = fresh_parakit(&root, args).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&root.join("models").display().to_string()),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn cache_list_reports_a_readable_directory_without_search_permission() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let root = common::fixture_root_with_files(
        "first-run",
        "cache-directory-without-search",
        &["models/hub/snapshot/model.gguf"],
    );
    let hub = root.join("models/hub");
    let snapshot = hub.join("snapshot");
    let permissions = fs::metadata(&hub).unwrap().permissions();
    fs::set_permissions(&hub, fs::Permissions::from_mode(0o400)).unwrap();
    let entry = fs::read_dir(&hub).and_then(|mut entries| entries.next().transpose());
    let metadata = fs::metadata(&snapshot);
    let output = fresh_parakit(&root, &["cache", "list"]).output();
    fs::set_permissions(&hub, permissions).unwrap();

    assert_eq!(entry.unwrap().unwrap().file_name(), "snapshot");
    if metadata.is_ok() {
        // A privileged test user can traverse despite the permission bits.
        return;
    }
    assert_eq!(
        metadata.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let output = output.unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(&snapshot.display().to_string()), "{error}");
    assert!(error.contains("Permission denied"), "{error}");
}

#[cfg(unix)]
#[test]
fn cache_list_follows_model_symlinks_and_ignores_dangling_links() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let root =
        common::fixture_root_with_files("first-run", "cache-symlinks", &["source/model.gguf"]);
    let models = root.join("models");
    let hub = models.join("hub");
    fs::create_dir_all(&hub).unwrap();
    symlink("../source/model.gguf", models.join("linked.gguf")).unwrap();
    symlink("../../source", hub.join("linked-snapshot")).unwrap();
    symlink("missing", models.join("dangling-file.gguf")).unwrap();
    symlink("missing", hub.join("dangling-dir")).unwrap();
    symlink("../source/model.gguf/missing", models.join("url")).unwrap();
    symlink(
        "../source/model.gguf/missing",
        models.join("dangling-through-file.gguf"),
    )
    .unwrap();
    symlink(
        "../../source/model.gguf/missing",
        hub.join("dangling-through-file"),
    )
    .unwrap();

    let output = fresh_parakit(&root, &["cache", "list"]).output().unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("linked.gguf:"), "{text}");
    assert!(text.contains("hub/linked-snapshot/model.gguf:"), "{text}");
    assert!(!text.contains("dangling"), "{text}");
}

#[test]
fn config_init_only_suggests_force_for_an_existing_file() {
    let root = common::fixture_root_with_files("first-run", "init-hint", &["existing.toml"]);
    for (path, suggest_force) in [(root.join("existing.toml"), true), (root.clone(), false)] {
        let output = fresh_parakit(&root, &["config", "init"])
            .arg("--config")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(error.contains("--force"), suggest_force, "{error}");
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn forced_init_does_not_redirect_a_retired_override_to_the_default() {
    let root = common::fixture_root_with_files(
        "first-run",
        "legacy-override",
        &["config/parakit/config.toml", "other.toml"],
    );
    let default = root.join("config/parakit/config.toml");
    let other = root.join("other.toml");
    std::fs::write(&default, "# personal").unwrap();
    let mut init = fresh_parakit(&root, &["config", "init", "--force"]);
    init.env("PARAKIT_CONFIG_PATH", &other);
    let rejected = init.output().unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("--config"));
    assert!(std::fs::read(&other).unwrap().is_empty());

    let explicit = init.arg("--config").arg(&other).output().unwrap();
    assert!(explicit.status.success(), "{explicit:?}");
    assert!(!std::fs::read(&other).unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&default).unwrap(), "# personal");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn missing_default_config_uses_defaults_until_the_user_creates_one() {
    let root = common::fixture_root_with_files("first-run", "absent-config", &[]);
    for args in [&["config", "show"][..], &["cache", "list"]] {
        let output = fresh_parakit(&root, args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert!(!root.join("config/parakit/config.toml").exists());
        let text = String::from_utf8(output.stdout).unwrap();
        if args[0] == "config" {
            assert!(text.contains("exists: false") && text.contains("default: hosted Q8_0"));
        } else {
            assert!(text.contains("models: none"));
        }
    }
    let init = fresh_parakit(&root, &["config", "init"]).output().unwrap();
    assert!(init.status.success(), "{init:?}");
    let shown = fresh_parakit(&root, &["config", "show"]).output().unwrap();
    assert!(shown.status.success(), "{shown:?}");
    assert!(String::from_utf8_lossy(&shown.stdout).contains("exists: true"));
}
