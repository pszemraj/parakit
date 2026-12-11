//! Hosted preset acquisition and cache regressions.

use super::*;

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
            assert_eq!(dest, dir.join("parakeet-tdt-0.6b-v3-Q8_0.gguf"));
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

#[test]
fn preset_artifact_paths_match_the_installed_layout() {
    // Literals were captured from the shipped layout; do not derive them from
    // the preset accessors, or a wrong accessor would pass unnoticed. The Q6_K
    // column is where the Q6_K GGUF ends up: hosted for the Cohere presets,
    // locally quantized next to the Hub F16 source for the rest.
    let layout = [
        (
            ModelPreset::ParakeetV2,
            "hub/cstr--parakeet-tdt-0.6b-v2-GGUF--36b53b4aa55659104117d6b24cbfadca2dad63bc91c85953c140beb6499ee83f/parakeet-tdt-0.6b-v2-q8_0.gguf",
            "hub/cstr--parakeet-tdt-0.6b-v2-GGUF--71cb6caf49a55f3aeafefa0deac83cc14675d27982175f062254906ac48f6100/parakeet-tdt-0.6b-v2-q6_k.gguf",
        ),
        (
            ModelPreset::ParakeetV3,
            "parakeet-tdt-0.6b-v3-Q8_0.gguf",
            "hub/pszemraj--parakeet-tdt-0.6b-v3-gguf--46b0fed6f8c199b5b1e7e688b81e045dc87ca4fa906320309f3cd270210e0096/parakeet-tdt-0.6b-v3-q6_k.gguf",
        ),
        (
            ModelPreset::Qwen3Asr06b,
            "hub/cstr--qwen3-asr-0.6b-GGUF--2db962ae1f8675e5e76560e786c6d246e0cb7f0b67e7bf59d5164687f0a91d87/qwen3-asr-0.6b-q8_0.gguf",
            "hub/cstr--qwen3-asr-0.6b-GGUF--d4f583216af2c368595dc0d8cf0be62ba1a693981b3c41496c7e7c0578af9a47/qwen3-asr-0.6b-q6_k.gguf",
        ),
        (
            ModelPreset::Qwen3Asr17b,
            "hub/cstr--qwen3-asr-1.7b-GGUF--59cb108c3a56e9b5136571eb71a4dc9d8bbd49a11ffed03b3d1b7075926281c5/qwen3-asr-1.7b-q8_0.gguf",
            "hub/cstr--qwen3-asr-1.7b-GGUF--ce6adc8146f9b863e9975c6a2c3c29e3ea73c772e60d56577ec847c701dc91f9/qwen3-asr-1.7b-q6_k.gguf",
        ),
        (
            ModelPreset::CohereTranscribe2Nano,
            "hub/cstr--cohere-transcribe-2.0-nano-GGUF--0c70ed7ee09484936849d74394831c564a904b10221fe0303545abe5e6bb7593/cohere-transcribe-2-nano-q8_0.gguf",
            "hub/cstr--cohere-transcribe-2.0-nano-GGUF--b7526cd3d051ef8eee0b84333e414df3f24d7014a84b448781c2d1f896544770/cohere-transcribe-2-nano-q6_k.gguf",
        ),
        (
            ModelPreset::CohereTranscribe2,
            "hub/cstr--cohere-transcribe-2.0-GGUF--535dfeb76558bfa29382937b1c868851b10fed8008a670a4a515302db22aad45/cohere-transcribe-2-q8_0.gguf",
            "hub/cstr--cohere-transcribe-2.0-GGUF--9a3240a69ba1a7ff50b981b4604b0e4682a368b8483c432fd79375158601a665/cohere-transcribe-2-q6_k.gguf",
        ),
        (
            ModelPreset::ParakeetUltra,
            "hub/cstr--parakeet-ultra-GGUF--29aed534ad76b48a6c79acc906ba1d43fffb7006a985585492899a18d41408ba/parakeet-ultra-q8_0.gguf",
            "hub/cstr--parakeet-ultra-GGUF--158c95c796c3b6dee020bb25c04fd7ab55214c95adafba412e0dc1b1b3f9d101/parakeet-ultra-q6_k.gguf",
        ),
        (
            ModelPreset::ParakeetRedux,
            "hub/cstr--parakeet-redux-GGUF--1360b0031827d8f1ccbd51514626d179fed18e61b6a9ad7be1c7e69db1313e5d/parakeet-redux-q8_0.gguf",
            "hub/cstr--parakeet-redux-GGUF--3520de062247c142d6902dd95b44f25db59b2c6a9d97b25afa57f88e628764c3/parakeet-redux-q6_k.gguf",
        ),
    ];
    assert_eq!(
        layout.len(),
        <ModelPreset as clap::ValueEnum>::value_variants().len()
    );
    let dir = PathBuf::from("models-dir");
    let relative = |path: PathBuf| {
        path.strip_prefix(&dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    };
    for (preset, q8, q6) in layout {
        assert_eq!(relative(preset_cache_path(&dir, preset)), q8, "{preset:?}");
        assert_eq!(
            relative(preset_q6_cache_path(&dir, preset)),
            q6,
            "{preset:?}"
        );
    }
}

#[test]
#[ignore = "requires access to the public Hugging Face Hub"]
fn preset_artifacts_and_source_revisions_exist_on_hub() {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap();
    for &preset in <ModelPreset as clap::ValueEnum>::value_variants() {
        // A locally quantized Q6_K needs its hosted F16 source.
        let q6_input = match preset.q6_artifact() {
            Q6Artifact::Hosted(filename) => filename,
            Q6Artifact::Quantize { f16_filename, .. } => f16_filename,
        };
        let hosted = [preset.filename(), q6_input]
            .into_iter()
            .map(|filename| (preset.repo(), preset.revision(), Some(filename)));
        let checkpoint = match preset.checkpoint_source() {
            CheckpointSource::Hub { repo, revision } => Some((repo, revision, None)),
            CheckpointSource::HostedOnly | CheckpointSource::OfficialNemo => None,
        };
        for (repo, revision, filename) in hosted.chain(checkpoint) {
            let url = format!(
                "{}/api/models/{repo}/revision/{revision}",
                net::HF_DEFAULT_ENDPOINT
            );
            let response = client
                .get(&url)
                .send()
                .and_then(reqwest::blocking::Response::error_for_status)
                .unwrap_or_else(|error| panic!("{}: {url}: {error}", preset.id()));
            let metadata: serde_json::Value =
                serde_json::from_str(&response.text().unwrap()).unwrap();
            if revision != "main" {
                assert_eq!(metadata["sha"].as_str(), Some(revision), "{url}");
            }
            if let Some(filename) = filename {
                assert!(
                    metadata["siblings"]
                        .as_array()
                        .expect("Hub model metadata lists its files")
                        .iter()
                        .any(|file| file["rfilename"].as_str() == Some(filename)),
                    "{}: {filename} is absent from {url}",
                    preset.id()
                );
            }
        }
    }
}
