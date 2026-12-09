//! Fetch transaction, download resume, source-lock, and URL file-name regressions.

use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{mpsc, Arc, Barrier};
use std::time::{Duration, Instant};

fn write_unlaunchable_quantizer(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::write(path, "#!/parakit-test/missing-interpreter\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(not(unix))]
    std::fs::write(path, b"not an executable").unwrap();
}

#[test]
fn optional_conversion_tools_use_only_path() {
    const MODE: &str = "PARAKIT_TOOL_LOOKUP_TEST";
    const LOOKUP_PATH: &str = "PARAKIT_TOOL_LOOKUP_PATH";
    if let Ok(mode) = env::var(MODE) {
        // Keep loader DLL paths until this isolated child has started.
        env::set_var("PATH", env::var_os(LOOKUP_PATH).unwrap());
        if mode.starts_with("force") {
            let dir = PathBuf::from(env::var_os("PATH").unwrap());
            let paths = FetchPaths {
                nemo: dir.join(NEMO_FILENAME),
                f16: dir.join(F16_FILENAME),
                q8: dir.join(Q8_FILENAME),
            };
            for path in [&paths.nemo, &paths.f16, &paths.q8] {
                std::fs::write(path, b"cached artifact").unwrap();
            }
            let options = FetchOptions {
                force: true,
                quiet: true,
                verbose: false,
                source: FetchSource::OfficialNemo {
                    keep_nemo: true,
                    keep_f16: true,
                },
            };
            let cached = [paths.nemo.clone(), paths.f16.clone(), paths.q8.clone()];
            let error = run_official_nemo_with_paths(
                &options,
                "https://example.invalid",
                None,
                true,
                true,
                paths,
            )
            .unwrap_err();
            let expected = if mode == "force" {
                "convert-parakeet-to-gguf.py was not found on PATH"
            } else {
                "Conversion requires Python 3"
            };
            assert!(error.to_string().contains(expected), "{error:#}");
            for path in cached {
                assert_eq!(std::fs::read(path).unwrap(), b"cached artifact");
            }
            return;
        }
        let result = tool_path("convert-parakeet-to-gguf.py");
        if mode == "found" {
            assert_eq!(
                result.unwrap(),
                PathBuf::from(env::var_os("PATH").unwrap()).join("convert-parakeet-to-gguf.py")
            );
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("convert-parakeet-to-gguf.py was not found on PATH"));
            assert!(error.contains("optional conversion tools"));
        }
        return;
    }
    let root = crate::test_support::fixture_root("parakit-fetch-tests", "tool-lookup");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    std::fs::write(
        root.join("convert-parakeet-to-gguf.py"),
        "# separately installed script\n",
    )
    .unwrap();
    let force = root.join("force");
    std::fs::create_dir_all(&force).unwrap();
    crate::test_support::write_script_fixture(
        &force.join(exe_name("crispasr-quantize")),
        "#!/bin/sh\nexit 1\n",
    );
    let no_python = root.join("force-no-python");
    std::fs::create_dir_all(&no_python).unwrap();
    crate::test_support::write_script_fixture(
        &no_python.join(exe_name("crispasr-quantize")),
        "#!/bin/sh\nexit 1\n",
    );
    std::fs::write(no_python.join("convert-parakeet-to-gguf.py"), b"unused").unwrap();
    for (mode, path) in [
        ("found", root.clone()),
        ("missing", root.join("absent")),
        ("force", force),
        ("force-no-python", no_python),
    ] {
        let output = crate::test_support::exact_test_command(
            "fetch::tests::optional_conversion_tools_use_only_path",
        )
        .env(MODE, mode)
        .env(LOOKUP_PATH, path)
        .output()
        .unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
    }
}

#[test]
fn q6_acquisition_preserves_cached_models_and_reports_preparation() {
    const CASE: &str = "PARAKIT_Q6_ACQUISITION_CASE";
    if let Ok(case) = std::env::var(CASE) {
        let dir = crate::test_support::fixture_root("parakit-fetch-tests", &case);
        let preset = ModelPreset::ParakeetV3;
        let (owner, repo) = preset.repo().split_once('/').unwrap();
        let parent = hub::hub_cache_dir(&dir, owner, repo, preset.revision(), F16_FILENAME);
        let q6 = parent.join("parakeet-tdt-0.6b-v3-q6_k.gguf");
        if case == "preflight" {
            // Keep the original PATH until after the test process loads its DLLs.
            env::set_var("PATH", dir.join("missing-bin"));
            let error = ensure_q6_quantizer(&dir, preset).unwrap_err().to_string();
            let install_flag = if cfg!(windows) {
                "--quantizer-only"
            } else {
                "--features quantizer"
            };
            assert!(error.contains(install_flag), "{error}");
            assert!(
                !parent.exists(),
                "preflight should leave the cache untouched"
            );

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;

                let bin = dir.join("copied-bin");
                std::fs::create_dir(&bin).unwrap();
                let helper = bin.join("crispasr-quantize");
                std::fs::write(&helper, "#!/bin/sh\nexit 1\n").unwrap();
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o644)).unwrap();
                // Some filesystems, including WSL DrvFs without metadata, ignore chmod.
                if std::fs::metadata(helper).unwrap().permissions().mode() & 0o111 == 0 {
                    env::set_var("PATH", bin);
                    let error = ensure_q6_quantizer(&dir, preset).unwrap_err().to_string();
                    assert!(error.contains(install_flag), "{error}");
                    assert!(!parent.exists());
                }
            }

            std::fs::create_dir_all(&parent).unwrap();
            std::fs::write(q6, b"cached Q6").unwrap();
            ensure_q6_quantizer(&dir, preset).unwrap();
            return;
        }
        std::fs::create_dir_all(&parent).unwrap();
        let f16 = parent.join(F16_FILENAME);
        let private_f16 = artifact_sidecar_path(&f16, ".q6-source");
        let q8 = preset_cache_path(&dir, preset);
        std::fs::write(&q8, b"existing Q8").unwrap();
        let keeps_explicit_f16 = matches!(case.as_str(), "cached" | "force");
        if keeps_explicit_f16 {
            std::fs::write(&f16, b"explicit F16").unwrap();
        }
        let (endpoint, server) = if case == "cached" {
            ("https://example.invalid".to_owned(), None)
        } else {
            let (url, server) = serve_model_once(b"fresh F16");
            (
                url.strip_suffix("/model.gguf").unwrap().to_owned(),
                Some(server),
            )
        };
        let options = FetchOptions {
            force: case == "force",
            quiet: true,
            verbose: false,
            source: FetchSource::PresetQ6(preset),
        };
        if options.force {
            std::fs::write(&q6, b"old Q6").unwrap();
        }
        let begin_quantization = || -> Result<Option<File>> {
            #[cfg(windows)]
            if case == "locked-cleanup" {
                use std::os::windows::fs::OpenOptionsExt;

                // Allow the quantizer to read the input but deny its removal until this guard drops.
                return Ok(Some(
                    OpenOptions::new()
                        .read(true)
                        .share_mode(0x1 | 0x2)
                        .open(&private_f16)?,
                ));
            }
            Ok(None)
        };
        assert_eq!(
            run_preset_q6(
                &options,
                &endpoint,
                None,
                preset,
                &dir,
                begin_quantization,
                None
            )
            .unwrap(),
            q6
        );
        if let Some(server) = server {
            assert!(server.join().unwrap().contains(F16_FILENAME));
        }
        assert_eq!(
            std::fs::read(&q6).unwrap(),
            if case == "cached" {
                b"explicit F16".as_slice()
            } else {
                b"fresh F16".as_slice()
            }
        );
        if keeps_explicit_f16 {
            assert_eq!(std::fs::read(&f16).unwrap(), b"explicit F16");
        } else {
            assert!(!f16.exists());
        }
        let input = std::fs::read_to_string(q6.with_extension("gguf.input")).unwrap();
        assert_eq!(
            Path::new(&input),
            if case == "cached" { &f16 } else { &private_f16 }
        );
        assert_eq!(private_f16.exists(), case == "locked-cleanup");
        assert_eq!(std::fs::read(q8).unwrap(), b"existing Q8");
        let cached_options = FetchOptions {
            force: false,
            ..options
        };
        assert_eq!(
            run_preset_q6(
                &cached_options,
                "https://example.invalid",
                None,
                preset,
                &dir,
                || -> Result<()> { panic!("cached Q6_K should not start quantization") },
                None,
            )
            .unwrap(),
            q6
        );
        assert!(!private_f16.exists());
        if keeps_explicit_f16 {
            assert_eq!(std::fs::read(&f16).unwrap(), b"explicit F16");
        }
        return;
    }
    let output = crate::test_support::exact_test_command(
        "fetch::tests::q6_acquisition_preserves_cached_models_and_reports_preparation",
    )
    .env(CASE, "preflight")
    .output()
    .unwrap();
    assert!(output.status.success(), "preflight: {output:?}");
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "q6-cache");
    for (preset, f16_name, q6_name) in [
        (
            ModelPreset::ParakeetV2,
            "parakeet-tdt-0.6b-v2.gguf",
            "parakeet-tdt-0.6b-v2-q6_k.gguf",
        ),
        (
            ModelPreset::ParakeetV3,
            F16_FILENAME,
            "parakeet-tdt-0.6b-v3-q6_k.gguf",
        ),
        (
            ModelPreset::Qwen3Asr06b,
            "qwen3-asr-0.6b.gguf",
            "qwen3-asr-0.6b-q6_k.gguf",
        ),
        (
            ModelPreset::Qwen3Asr17b,
            "qwen3-asr-1.7b-f16.gguf",
            "qwen3-asr-1.7b-q6_k.gguf",
        ),
        (
            ModelPreset::ParakeetUltra,
            "parakeet-ultra-f16.gguf",
            "parakeet-ultra-q6_k.gguf",
        ),
        (
            ModelPreset::ParakeetRedux,
            "parakeet-redux-f16.gguf",
            "parakeet-redux-q6_k.gguf",
        ),
    ] {
        let (owner, repo) = preset.repo().split_once('/').unwrap();
        let parent = hub::hub_cache_dir(&dir, owner, repo, preset.revision(), f16_name);
        std::fs::create_dir_all(&parent).unwrap();
        let q6 = parent.join(q6_name);
        std::fs::write(&q6, b"cached Q6").unwrap();
        let temporary_f16 = artifact_sidecar_path(&parent.join(f16_name), ".q6-source");
        std::fs::write(&temporary_f16, b"leftover private input").unwrap();
        let q8 = preset_cache_path(&dir, preset);
        std::fs::create_dir_all(q8.parent().unwrap()).unwrap();
        std::fs::write(&q8, b"existing Q8").unwrap();
        let options = FetchOptions {
            force: false,
            quiet: true,
            verbose: false,
            source: FetchSource::PresetQ6(preset),
        };
        assert_eq!(
            run_preset_q6(
                &options,
                "https://example.invalid",
                None,
                preset,
                &dir,
                || -> Result<()> { panic!("cached Q6_K should not start quantization") },
                None,
            )
            .unwrap(),
            q6
        );
        assert!(!parent.join(f16_name).exists());
        assert!(!temporary_f16.exists());
        assert_eq!(std::fs::read(q8).unwrap(), b"existing Q8");
    }

    // The installed quantizer is resolved from PATH on every platform.
    {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let source = bin.join("quantizer.rs");
        std::fs::write(&source, r#"
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    assert_eq!(args[2], "q6_k");
    assert_eq!(std::env::var("CRISPASR_QWEN3ASR_QUANT_AUDIO").unwrap(), "0");
    std::fs::copy(&args[0], &args[1]).unwrap();
    std::fs::write(std::path::Path::new(&args[1]).with_extension("input"), args[0].to_str().unwrap()).unwrap();
}
"#).unwrap();
        let quantizer = bin.join(exe_name("crispasr-quantize"));
        let compiled = Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&quantizer)
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{compiled:?}");
        let broken = dir.join("broken-bin");
        std::fs::create_dir_all(&broken).unwrap();
        let name = exe_name("crispasr-quantize");
        let sibling = broken.join(&name);
        write_unlaunchable_quantizer(&sibling);
        let search_path = env::join_paths([&bin, &broken, &bin]).unwrap();
        assert_eq!(
            quantizer_candidates(
                &name,
                Some(&broken.join(exe_name("parakit"))),
                Some(&search_path)
            ),
            [sibling, quantizer]
        );

        let mut paths = vec![broken, bin];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        let path = std::env::join_paths(paths).unwrap();
        let cases = ["cached", "cold", "force"];
        #[cfg(windows)]
        let cases = cases.into_iter().chain(["locked-cleanup"]);
        for case in cases {
            let output = crate::test_support::exact_test_command(
                "fetch::tests::q6_acquisition_preserves_cached_models_and_reports_preparation",
            )
            .env(CASE, case)
            .env("PATH", &path)
            .output()
            .unwrap();
            assert!(output.status.success(), "{case}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                stderr.matches("preparing parakeet-v3 Q6_K").count(),
                1,
                "{case}: {stderr}"
            );
            assert_eq!(
                stderr.contains("temporary input cleanup failed"),
                case == "locked-cleanup",
                "{case}: {stderr}"
            );
            assert!(
                !String::from_utf8_lossy(&output.stdout).contains("parakit:"),
                "{case}: {output:?}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn failed_q6_quantization_preserves_completed_model_and_cleans_staging() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "q6-failure");
    let quantizer = dir.join("quantizer");
    let f16 = dir.join("f16.gguf");
    let q6 = dir.join("q6.gguf");
    std::fs::write(&f16, b"source").unwrap();
    std::fs::write(&q6, b"completed").unwrap();
    let options = FetchOptions {
        force: true,
        quiet: true,
        verbose: false,
        source: FetchSource::PresetQ6(ModelPreset::Qwen3Asr06b),
    };
    let staging = q6.with_extension("gguf.quantizing");
    for cancel in [false, true] {
        let last_command = if cancel { "exec sleep 10" } else { "exit 1" };
        crate::test_support::write_script_fixture(
            &quantizer,
            &format!(
                "#!/bin/sh\n[ \"$3\" = q6_k ] && [ \"$CRISPASR_QWEN3ASR_QUANT_AUDIO\" = 0 ] || exit 2\nprintf partial > \"$2\"\n{last_command}\n"
            ),
        );
        let cancelled = || cancel && staging.is_file();
        let error = quantize_gguf(
            &f16,
            &q6,
            std::slice::from_ref(&quantizer),
            "q6_k",
            &options,
            cancel.then_some(&cancelled as &dyn Fn() -> bool),
        )
        .unwrap_err();
        let expected = if cancel {
            "model quantization cancelled by daemon stop"
        } else {
            "preparing Q6_K model failed"
        };
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert_eq!(std::fs::read(&q6).unwrap(), b"completed");
        assert!(!staging.exists());
    }
}

#[test]
fn quantizer_falls_back_when_spawn_fails() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "quantizer-fallback");
    let f16 = dir.join("f16.gguf");
    let q6 = dir.join("q6.gguf");
    let broken = dir.join(exe_name("broken-quantizer"));
    let (fails, fallback) = if cfg!(windows) {
        (dir.join("fails.cmd"), dir.join("fallback.cmd"))
    } else {
        (dir.join("fails"), dir.join("fallback"))
    };
    std::fs::write(&f16, b"unquantized model").unwrap();
    write_unlaunchable_quantizer(&broken);
    crate::test_support::write_script_fixture(
        &fails,
        if cfg!(windows) {
            "@exit /b 1\r\n"
        } else {
            "#!/bin/sh\nexit 1\n"
        },
    );
    crate::test_support::write_script_fixture(
        &fallback,
        if cfg!(windows) {
            "@copy /Y /B \"%~1\" \"%~2\" >nul\r\n"
        } else {
            "#!/bin/sh\ncp \"$1\" \"$2\"\n"
        },
    );
    for verbose in [false, true] {
        let options = FetchOptions {
            force: false,
            quiet: false,
            verbose,
            source: FetchSource::PresetQ6(ModelPreset::ParakeetV3),
        };
        let quantizers = [broken.clone(), broken.clone(), fallback.clone()];
        quantize_gguf(&f16, &q6, &quantizers, "q6_k", &options, None).unwrap();
        assert_eq!(std::fs::read(&q6).unwrap(), b"unquantized model");

        std::fs::write(&q6, b"existing model").unwrap();
        let quantizers = [fails.clone(), fallback.clone()];
        assert!(quantize_gguf(&f16, &q6, &quantizers, "q6_k", &options, None).is_err());
        assert_eq!(std::fs::read(&q6).unwrap(), b"existing model");
    }
}

#[test]
fn all_presets_reuse_cached_artifacts_without_network() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "preset-cache");
    for &preset in <ModelPreset as clap::ValueEnum>::value_variants() {
        let dest = preset_cache_path(&dir, preset);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"cached-model").unwrap();
        let options = FetchOptions {
            force: false,
            quiet: true,
            verbose: false,
            source: FetchSource::Preset(preset),
        };
        assert_eq!(
            run_preset(
                &options,
                "https://example.invalid",
                None,
                preset,
                preset.filename(),
                &dir,
            )
            .unwrap(),
            dest
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"cached-model");
        if preset == ModelPreset::ParakeetV3 {
            assert_eq!(dest, dir.join(Q8_FILENAME));
        } else {
            let (owner, repo) = preset.repo().split_once('/').unwrap();
            let custom_hub_path =
                hub::hub_cache_dir(&dir, owner, repo, preset.revision(), preset.filename())
                    .join(preset.filename());
            assert_eq!(dest, custom_hub_path);
        }
    }
}

#[test]
fn cohere_presets_fetch_pinned_hosted_q6_without_local_quantization() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "cohere-q6");
    for (preset, repo, revision, filename) in [
        (
            ModelPreset::CohereTranscribe2Nano,
            "cohere-transcribe-2.0-nano-GGUF",
            "e6ea048e799a67d0d41085ccb48d72f34a6aaecb",
            "cohere-transcribe-2-nano-q6_k.gguf",
        ),
        (
            ModelPreset::CohereTranscribe2,
            "cohere-transcribe-2.0-GGUF",
            "22225efed010d41d55c7b6e188111088fab07be4",
            "cohere-transcribe-2-q6_k.gguf",
        ),
    ] {
        let dest = hub::hub_cache_dir(&dir, "cstr", repo, revision, filename).join(filename);
        assert!(!dest.exists());
        ensure_q6_quantizer(&dir, preset).unwrap();
        let options = FetchOptions {
            force: false,
            quiet: true,
            verbose: false,
            source: FetchSource::PresetQ6(preset),
        };
        let request_model = |endpoint: &str| {
            run_preset_q6(
                &options,
                endpoint,
                None,
                preset,
                &dir,
                || -> Result<()> { panic!("hosted model must not run the local quantizer") },
                None,
            )
            .unwrap()
        };
        let (url, server) = serve_model_once(b"hosted-cohere-q6");
        assert_eq!(
            request_model(url.strip_suffix("/model.gguf").unwrap()),
            dest
        );
        let request = server.join().unwrap();
        assert!(request.starts_with(&format!("GET /cstr/{repo}/resolve/{revision}/{filename} ")));
        assert_eq!(std::fs::read(&dest).unwrap(), b"hosted-cohere-q6");
        assert_eq!(request_model("https://example.invalid"), dest);
        assert!(!preset_cache_path(&dir, preset).exists());
    }
}

#[test]
fn preset_force_fetches_exact_artifact_from_mirror_with_token() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "preset-force");
    let preset = ModelPreset::Qwen3Asr06b;
    let dest = preset_cache_path(&dir, preset);
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::write(&dest, b"cached-model").unwrap();
    std::fs::write(partial_path(&dest), b"stale-partial").unwrap();
    let (url, server) = serve_model_once(b"fresh-model");
    let endpoint = url.strip_suffix("/model.gguf").unwrap();
    let options = FetchOptions {
        force: true,
        quiet: true,
        verbose: false,
        source: FetchSource::Preset(preset),
    };
    assert_eq!(
        run_preset(
            &options,
            endpoint,
            Some("preset-token"),
            preset,
            preset.filename(),
            &dir,
        )
        .unwrap(),
        dest
    );
    let request = server.join().unwrap();
    assert!(request.starts_with(&format!(
        "GET /cstr/qwen3-asr-0.6b-GGUF/resolve/{}/qwen3-asr-0.6b-q8_0.gguf ",
        preset.revision()
    )));
    assert!(request
        .to_ascii_lowercase()
        .contains("authorization: bearer preset-token\r\n"));
    assert!(!request.to_ascii_lowercase().contains("\r\nrange:"));
    assert_eq!(std::fs::read(dest).unwrap(), b"fresh-model");
}

#[test]
fn failed_preset_download_never_publishes_or_replaces_a_model() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "preset-failure");
    let preset = ModelPreset::ParakeetRedux;
    let dest = preset_cache_path(&dir, preset);
    for cached in [false, true] {
        if cached {
            std::fs::write(&dest, b"existing-model").unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request_headers(&mut stream);
            stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        let options = FetchOptions {
            force: cached,
            quiet: true,
            verbose: false,
            source: FetchSource::Preset(preset),
        };
        let error =
            run_preset(&options, &endpoint, None, preset, preset.filename(), &dir).unwrap_err();
        server.join().unwrap();
        assert!(format!("{error:#}").contains("404"), "{error:#}");
        if cached {
            assert_eq!(std::fs::read(&dest).unwrap(), b"existing-model");
        } else {
            assert!(!dest.exists());
        }
    }
}

fn read_request_headers(stream: &mut impl Read) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let count = stream.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..count]);
    }
    request
}

fn serve_model_once(body: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request_text = String::from_utf8(read_request_headers(&mut stream)).unwrap();
        let status = if request_text.to_ascii_lowercase().contains("\r\nrange:") {
            "206 Partial Content"
        } else {
            "200 OK"
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nETag: \"revision-2\"\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
        request_text
    });
    (format!("http://{address}/model.gguf"), handle)
}

fn serve_slow_model(body: &'static [u8]) -> (String, std::thread::JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let mut requests = 0;
        let mut deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && requests < 2 {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(err) => panic!("test server accept failed: {err}"),
            };
            // Windows inherits the listener's nonblocking mode on accept.
            stream.set_nonblocking(false).unwrap();
            requests += 1;

            read_request_headers(&mut stream);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"concurrent\"\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            let split = body.len() / 2;
            stream.write_all(&body[..split]).unwrap();
            stream.flush().unwrap();
            std::thread::sleep(Duration::from_millis(250));
            stream.write_all(&body[split..]).unwrap();
            deadline = Instant::now() + Duration::from_millis(300);
        }
        requests
    });
    (format!("http://{address}/model.gguf"), handle)
}

#[test]
fn move_into_place_replaces_existing_file() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "move-into-place");
    let src = dir.join("model.gguf.part");
    let dst = dir.join("model.gguf");
    std::fs::write(&src, b"new").unwrap();
    std::fs::write(&dst, b"old").unwrap();

    move_into_place(&src, &dst).unwrap();

    assert!(!src.exists());
    assert_eq!(std::fs::read(&dst).unwrap(), b"new");
}

#[cfg(windows)]
#[test]
fn failed_windows_model_replacement_preserves_existing_file() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "locked-staging");
    let src = dir.join("model.gguf.part");
    let dst = dir.join("model.gguf");
    std::fs::write(&src, b"new").unwrap();
    std::fs::write(&dst, b"old").unwrap();
    let locked = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&src)
        .unwrap();

    assert!(move_into_place(&src, &dst).is_err());
    drop(locked);

    assert_eq!(std::fs::read(&dst).unwrap(), b"old");
    assert_eq!(std::fs::read(&src).unwrap(), b"new");
}

#[test]
fn partial_path_uses_the_gguf_part_staging_convention() {
    assert_eq!(
        partial_path(Path::new("/cache/models/hub/o--r/model-Q8_0.gguf")),
        Path::new("/cache/models/hub/o--r/model-Q8_0.gguf.part")
    );
}

#[test]
fn force_discards_a_resumable_partial_without_hashing_the_download() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "force-partial");
    let dest = dir.join("model.gguf");
    let partial = partial_path(&dest);
    std::fs::write(&partial, b"stale-prefix").unwrap();
    let mut validator = partial.as_os_str().to_os_string();
    validator.push(".validator");
    std::fs::write(PathBuf::from(validator), b"\"revision-1\"").unwrap();

    let (url, server) = serve_model_once(b"fresh-model");
    let options = FetchOptions {
        force: true,
        quiet: true,
        verbose: false,
        source: FetchSource::Url {
            url: url.clone(),
            sha256: None,
        },
    };
    let client = Client::builder().no_proxy().build().unwrap();
    download_and_verify(&options, &client, &url, &dest, None, None).unwrap();
    let request = server.join().unwrap();

    assert!(!request.to_ascii_lowercase().contains("\r\nrange:"));
    assert_eq!(std::fs::read(&dest).unwrap(), b"fresh-model");
}

#[test]
fn concurrent_downloads_share_one_destination_transaction() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "concurrent");
    let dest = dir.join("model.gguf");
    let (url, server) = serve_slow_model(b"complete-model");
    let barrier = Arc::new(Barrier::new(3));

    let downloads = (0..2)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let url = url.clone();
            let dest = dest.clone();
            std::thread::spawn(move || {
                let options = FetchOptions {
                    force: false,
                    quiet: true,
                    verbose: false,
                    source: FetchSource::Url {
                        url: url.clone(),
                        sha256: None,
                    },
                };
                let client = Client::builder().no_proxy().build().unwrap();
                barrier.wait();
                download_and_verify(&options, &client, &url, &dest, None, None)
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();

    for download in downloads {
        download.join().unwrap().unwrap();
    }
    assert_eq!(server.join().unwrap(), 1);
    assert_eq!(std::fs::read(dest).unwrap(), b"complete-model");
}

#[test]
fn source_rebuild_waits_for_destination_transaction_and_rechecks_cache() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "source-lock");
    let paths = FetchPaths {
        nemo: dir.join(NEMO_FILENAME),
        f16: dir.join(F16_FILENAME),
        q8: dir.join(Q8_FILENAME),
    };
    let held_lock = acquire_artifact_lock(&paths.q8).unwrap();
    let q8 = paths.q8.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();

    let rebuild = std::thread::spawn(move || {
        let options = FetchOptions {
            force: false,
            quiet: true,
            verbose: false,
            source: FetchSource::OfficialNemo {
                keep_nemo: true,
                keep_f16: true,
            },
        };
        started_tx.send(()).unwrap();
        let result = run_official_nemo_with_paths(
            &options,
            "https://example.invalid",
            None,
            true,
            true,
            paths,
        );
        done_tx.send(result).unwrap();
    });

    started_rx.recv().unwrap();
    assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err());
    std::fs::write(&q8, b"completed-by-first-fetch").unwrap();
    drop(held_lock);

    assert_eq!(
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap(),
        q8
    );
    rebuild.join().unwrap();
}

#[test]
fn explicit_checksum_mismatch_fails_after_one_download() {
    let dir = crate::test_support::fixture_root("parakit-fetch-tests", "sha-mismatch");
    let dest = dir.join("model.gguf");
    let (url, server) = serve_model_once(b"changed-model");
    let options = FetchOptions {
        force: false,
        quiet: true,
        verbose: false,
        source: FetchSource::Url {
            url: url.clone(),
            sha256: Some("0".repeat(64)),
        },
    };
    let client = Client::builder().no_proxy().build().unwrap();

    let error = download_and_verify(&options, &client, &url, &dest, None, Some(&"0".repeat(64)))
        .unwrap_err();
    let request = server.join().unwrap();

    assert!(error.to_string().contains("checksum mismatch"));
    assert!(request.starts_with("GET "));
    assert!(!dest.exists());
}

#[test]
fn url_file_name_cases() {
    for (name, url, expect) in [
        (
            "strips a query string",
            "https://example.com/models/model.gguf?download=true",
            Some("model.gguf"),
        ),
        (
            "strips a fragment",
            "https://example.com/models/model.gguf#frag",
            Some("model.gguf"),
        ),
        (
            "treats a backslash as a Windows path separator",
            "https://example.com/models\\nested\\model.gguf",
            Some("model.gguf"),
        ),
        (
            "rejects a URL with no path segment",
            "https://example.com/",
            None,
        ),
        (
            "rejects a URL whose path ends in a slash",
            "https://example.com/models/",
            None,
        ),
        (
            "rejects a parent-directory segment",
            "https://example.com/models/..",
            None,
        ),
        (
            "rejects a Windows device name with an extension",
            "https://example.com/models/CON.gguf",
            None,
        ),
        (
            "rejects a numbered Windows device name case-insensitively",
            "https://example.com/models/com1.GGUF",
            None,
        ),
        (
            "does not reject a device-name prefix",
            "https://example.com/models/computer.gguf",
            Some("computer.gguf"),
        ),
        (
            "does not reject a device number outside the reserved range",
            "https://example.com/models/LPT10.gguf",
            Some("LPT10.gguf"),
        ),
        (
            "rejects a device name before a second extension",
            "https://example.com/models/prn.model.gguf",
            None,
        ),
        (
            "rejects a device name with a superscript digit",
            "https://example.com/models/lpt².gguf",
            None,
        ),
    ] {
        assert_eq!(url_file_name(url).ok().as_deref(), expect, "{name}");
    }
}

#[test]
fn download_file_names_reject_windows_invalid_characters() {
    for name in [
        "model<variant.gguf",
        "model>variant.gguf",
        "model:stream.gguf",
        "model\"variant.gguf",
        "model/variant.gguf",
        "model\\variant.gguf",
        "model|variant.gguf",
        "model?variant.gguf",
        "model*variant.gguf",
        "model.gguf.",
        "model.gguf ",
        "model\u{1f}.gguf",
    ] {
        assert!(
            validate_download_file_name(name).is_err(),
            "{name:?} should be rejected"
        );
    }
}

#[test]
fn config_model_hint_paths_round_trip_through_toml() {
    for path in [
        r"C:\Users\Name With Space\models\model.gguf",
        "target/models/model \"Q8_0\".gguf",
        "target/models/José/model\ncontinued.gguf",
    ] {
        let literal = toml_path_literal(Path::new(path));
        let parsed: toml::Value = format!("daemon.model = {literal}").parse().unwrap();

        assert_eq!(parsed["daemon"]["model"].as_str(), Some(path), "{path:?}");
    }
}

#[test]
fn url_cache_key_includes_the_exact_url() {
    let models = Path::new("target/tmp/models");
    assert_ne!(
        url_cache_dir(models, "https://one.example/model.gguf"),
        url_cache_dir(models, "https://two.example/model.gguf")
    );
    assert_eq!(
        url_cache_dir(models, "https://one.example/model.gguf"),
        url_cache_dir(models, "https://one.example/model.gguf")
    );
}
