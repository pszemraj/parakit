//! Regression coverage for the BLAS provider used by bundled builds.

#[path = "../build/blas.rs"]
mod blas;
mod common;
#[allow(dead_code)]
#[path = "../build/native_link.rs"]
mod native_link;
#[path = "../build/openblas_roots.rs"]
mod openblas_roots;
#[path = "../build/unix_openblas.rs"]
mod unix_openblas;
#[path = "../build/windows_openblas.rs"]
mod windows_openblas;
#[allow(dead_code)]
#[path = "../build/windows_runtime.rs"]
mod windows_runtime;

use std::{env, path::Path, process::Command};

fn target_is_apple() -> bool {
    matches!(
        env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("macos" | "ios")
    )
}

fn target_is_linux() -> bool {
    env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
}

fn target_is_windows() -> bool {
    env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
}

#[test]
fn selects_provider_and_stages_runtime() {
    // The build script reads process-wide environment variables.
    const CHILD: &str = "PARAKIT_BLAS_SELECTION_TEST_CHILD";
    if env::var_os(CHILD).is_some() {
        for dll in blas::configure(&mut cmake::Config::new(".")) {
            println!("staged DLL {}", dll.display());
        }
        return;
    }
    let root = common::fixture_root_with_files(
        "blas-selection-tests",
        "prefix",
        &[
            "explicit/include/cblas.h",
            "explicit/lib/openblas.lib",
            "explicit/bin/openblas.dll",
            "configured/include/cblas.h",
            "configured/lib/openblas.lib",
            "configured/bin/libopenblas.dll",
            "unix/include/cblas.h",
            "unix/lib/libopenblas.so",
        ],
    );
    let explicit = root.join("explicit");
    let configured = root.join("configured");
    let invalid = root.join("missing");
    let unix = root.join("unix");

    let command = |target_os: &str, request: &str| {
        let mut command = Command::new(env::current_exe().unwrap());
        for name in openblas_roots::OPENBLAS_DISCOVERY_ENV_VARS {
            command.env_remove(name);
        }
        command
            .args([
                "--exact",
                "selects_provider_and_stages_runtime",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("CARGO_CFG_TARGET_OS", target_os)
            .env("CARGO_CFG_TARGET_ARCH", "x86_64")
            .env("CARGO_CFG_TARGET_ENV", "msvc")
            .env("PARAKIT_BLAS", request)
            .env_remove("BLAS_INCLUDE_DIRS")
            .env_remove("BLAS_LIBRARIES");
        command
    };
    let check = |case: &str, command: &mut Command, expected, dll: Option<&Path>| {
        let output = command.output().expect("run BLAS selector");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        match expected {
            Ok(provider) => {
                assert!(output.status.success(), "{case}: {stderr}");
                let selected = format!("PARAKIT_BUILD_BLAS_SELECTED={provider}");
                assert!(
                    stdout.lines().any(|line| line.ends_with(&selected)),
                    "{case}: {stdout}"
                );
                let staged = stdout
                    .lines()
                    .filter_map(|line| line.strip_prefix("staged DLL "))
                    .map(Path::new)
                    .collect::<Vec<_>>();
                assert_eq!(staged, dll.into_iter().collect::<Vec<_>>(), "{case}");
            }
            Err(message) => {
                assert!(!output.status.success(), "{case} unexpectedly succeeded");
                assert!(stderr.contains(message), "{case}: {stderr}");
            }
        }
    };
    for (request, provider) in [(" OFF ", "off"), ("YES", "generic"), ("intel-mkl", "mkl")] {
        check(
            request,
            &mut command("windows", request),
            Ok(provider),
            None,
        );
    }
    check(
        "Apple auto",
        command("macos", "auto").env_remove("PARAKIT_BLAS"),
        Ok("accelerate"),
        None,
    );
    check(
        "Accelerate rejected outside Apple",
        &mut command("windows", "apple"),
        Err("accelerate is only supported on Apple targets"),
        None,
    );
    check(
        "unknown provider",
        &mut command("windows", "unknown"),
        Err("unsupported PARAKIT_BLAS=unknown"),
        None,
    );
    check(
        "Linux configured prefix",
        command("linux", "auto").env("OPENBLAS_ROOT", &unix),
        Ok("openblas"),
        None,
    );
    let installed = |request: &str, prefix: &Path| {
        let mut command = command("windows", request);
        command
            .env("PARAKIT_OPENBLAS_ROOT", prefix)
            .env("OPENBLAS_ROOT", &configured);
        command
    };
    let expected_dll = explicit.join("bin/openblas.dll");
    check(
        "explicit prefix outranks configured prefix",
        &mut installed("auto", &explicit),
        Ok("openblas"),
        Some(&expected_dll),
    );
    check(
        "partial override preserves runtime staging",
        installed("openblas", &explicit).env("BLAS_INCLUDE_DIRS", "manual/include"),
        Ok("openblas"),
        Some(&expected_dll),
    );
    check(
        "complete override suppresses runtime staging",
        installed("openblas", &explicit)
            .env("BLAS_INCLUDE_DIRS", "manual/include")
            .env("BLAS_LIBRARIES", "manual/openblas.lib"),
        Ok("openblas"),
        None,
    );
    check(
        "auto falls back after an invalid prefix",
        &mut installed("auto", &invalid),
        Ok("openblas"),
        Some(&configured.join("bin/libopenblas.dll")),
    );
    check(
        "explicit OpenBLAS rejects an invalid prefix",
        &mut installed("openblas", &invalid),
        Err("does not contain a usable Windows OpenBLAS install"),
        None,
    );
    check(
        "Windows auto without OpenBLAS",
        &mut command("windows", "auto"),
        Ok("off"),
        None,
    );
    check(
        "explicit Windows OpenBLAS without an installation",
        &mut command("windows", "openblas"),
        Err("no usable target-compatible install was found"),
        None,
    );
    std::fs::remove_dir_all(root).unwrap();
}
