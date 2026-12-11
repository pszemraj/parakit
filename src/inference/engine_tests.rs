//! Engine open failures, live-model regressions, and Windows runtime default fixtures.

use super::*;
use clap::ValueEnum;

#[test]
#[ignore = "loads the repo-local Qwen model named by PARAKIT_LIVE_MODEL and runs CPU inference"]
fn loaded_qwen_restores_budget_and_recovers_after_incomplete_decode() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let model = std::path::PathBuf::from(
        std::env::var_os("PARAKIT_LIVE_MODEL").expect("PARAKIT_LIVE_MODEL"),
    )
    .canonicalize()
    .unwrap();
    assert!(
        model.starts_with(&root),
        "model must be inside the checkout"
    );
    let pcm = crate::audio_file::prepare_wav_for_model(
        &root.join("vendor/CrispASR/bindings/go/samples/jfk.wav"),
    )
    .unwrap()
    .samples;
    let options = InferenceOptions {
        qwen: QwenOptions {
            language: Some("en".into()),
            max_new_tokens: 1,
        },
        ..InferenceOptions::default()
    };
    let engine = Engine::open_with_options(model, 8, DeviceMode::Cpu, &options).unwrap();
    assert_eq!(engine.backend(), "qwen3");

    // Readiness temporarily raises a budget that cannot transcribe this speech.
    // Exercise it again after failure on the same native session.
    for _ in 0..2 {
        crate::inference::warmup::run(&engine, &[]).unwrap();
        let error = engine.transcribe(&pcm).unwrap_err().to_string();
        assert!(
            error.contains("crispasr_session_transcribe failed"),
            "{error}"
        );
    }

    engine.session.set_source_language("English").unwrap();
    engine.session.set_max_new_tokens(512).unwrap();
    let expected = engine.transcribe(&pcm).unwrap();
    assert!(!expected.trim().is_empty());
    engine.session.set_source_language("English").unwrap();
    engine.session.set_max_new_tokens(1).unwrap();
    assert!(engine.transcribe(&pcm).is_err());
    engine.session.set_source_language("English").unwrap();
    engine.session.set_max_new_tokens(512).unwrap();
    assert_eq!(engine.transcribe(&pcm).unwrap(), expected);
}

#[test]
#[ignore = "copies the repo-local Cohere model named by PARAKIT_LIVE_COHERE_MODEL and runs CPU inference"]
fn loaded_cohere_discards_chunks_that_end_without_eos() {
    use std::io::{Read, Seek, Write};
    // The Rust error is identical for exhausted generation and a full prompt.
    // Capture native stderr to distinguish the prefill guard from a later failure.
    const CHILD: &str = "PARAKIT_TEST_COHERE_CAPS";
    if std::env::var_os(CHILD).is_none() {
        // libtest names omit the crate segment that `module_path!` starts with.
        let (_, module) = module_path!().split_once("::").unwrap();
        let output = crate::test_support::exact_test_command(&format!(
            "{module}::loaded_cohere_discards_chunks_that_end_without_eos"
        ))
        .arg("--ignored")
        .env(CHILD, "1")
        .output()
        .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(
            stdout.contains("running 1 test"),
            "the child matched no test: {stdout}"
        );
        assert!(stderr.contains("chunk ended without EOS"), "{stderr}");
        assert!(stderr.contains("no room after the prompt"), "{stderr}");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let model = std::path::PathBuf::from(
        std::env::var_os("PARAKIT_LIVE_COHERE_MODEL").expect("PARAKIT_LIVE_COHERE_MODEL"),
    )
    .canonicalize()
    .unwrap();
    assert!(
        model.starts_with(&root),
        "model must be inside the checkout"
    );
    let jfk = crate::audio_file::prepare_wav_for_model(
        &root.join("vendor/CrispASR/bindings/go/samples/jfk.wav"),
    )
    .unwrap()
    .samples;
    // 44 s spans two chunks, which CPU decoding groups into one batch.
    let long = jfk.repeat(4);
    let open = |path| {
        Engine::open_with_options(path, 8, DeviceMode::Cpu, &InferenceOptions::default()).unwrap()
    };

    let engine = open(model.clone());
    assert_eq!(engine.backend(), "cohere_v2");
    for pcm in [&jfk, &long] {
        let text = engine.transcribe(pcm).unwrap();
        assert!(text.contains("country"), "{text}");
    }
    drop(engine);

    // Locate the decoder length in the GGUF header.
    let key = b"cohere_transcribe_v2.decoder.max_length";
    let mut header = vec![0; 8 << 20];
    std::fs::File::open(&model)
        .unwrap()
        .read_exact(&mut header)
        .unwrap();
    let hits: Vec<_> = header
        .windows(key.len())
        .enumerate()
        .filter_map(|(at, bytes)| (bytes == key).then_some(at + key.len()))
        .collect();
    assert_eq!(hits.len(), 1);
    // GGUF UINT32 type tag, then the default length 512.
    assert_eq!(header[hits[0]..hits[0] + 8], [4, 0, 0, 0, 0, 2, 0, 0]);
    let tmp = root.join("target/tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let scratch = tempfile::tempdir_in(tmp).unwrap();
    let capped = scratch.path().join("capped.gguf");
    std::fs::copy(&model, &capped).unwrap();
    // Leave six generation steps, then let the six-token prompt fill the context.
    for length in [12_u32, 6] {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&capped)
            .unwrap();
        file.seek(std::io::SeekFrom::Start(hits[0] as u64 + 4))
            .unwrap();
        file.write_all(&length.to_le_bytes()).unwrap();
        drop(file);

        let engine = open(capped.clone());
        for pcm in [&jfk, &long] {
            let error = engine.transcribe(pcm).unwrap_err().to_string();
            assert!(
                error.contains("crispasr_session_transcribe failed"),
                "{error}"
            );
        }
    }
}

#[test]
fn missing_model_path_fails_before_crispasr() {
    let err = match Engine::open(
        "target/tmp/definitely-missing-parakit-model.gguf",
        1,
        DeviceMode::Auto,
    ) {
        Ok(_) => panic!("missing model path should fail"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("model path is not a file"));
}

#[test]
fn out_of_range_thread_count_is_rejected_in_every_device_mode() {
    let too_many = usize::try_from(i32::MAX).unwrap() + 1;
    for device in DeviceMode::value_variants() {
        let err = match Engine::open(
            "target/tmp/definitely-missing-parakit-model.gguf",
            too_many,
            *device,
        ) {
            Ok(_) => panic!("{device:?}: an out-of-range thread count must fail"),
            Err(err) => err,
        };
        assert!(
            err.to_string()
                .contains("thread count is too large for CrispASR"),
            "{device:?}: {err:#}"
        );
    }
}

#[test]
fn empty_detected_backend_is_rejected() {
    let err = validate_detected_backend("  ".to_string()).expect_err("empty backend fails");

    assert!(err
        .to_string()
        .contains("backend detection returned an empty backend"));
}

#[test]
fn runtime_env_defaults_only_fill_unset_variables() {
    let existing = ["OPENBLAS_NUM_THREADS"];
    let defaults =
        windows_cpu_runtime_env_defaults(8, |key| existing.iter().any(|entry| entry == &key));

    assert_eq!(
        defaults,
        vec![
            RuntimeEnvDefault {
                key: "OMP_NUM_THREADS",
                value: "8".to_string(),
            },
            RuntimeEnvDefault {
                key: "OMP_WAIT_POLICY",
                value: "PASSIVE".to_string(),
            },
        ]
    );
}
