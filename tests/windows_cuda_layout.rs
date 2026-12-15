//! Integration coverage for Windows CUDA runtime DLL layout detection.

mod common;
#[path = "../build/windows_runtime.rs"]
mod windows_runtime;
use windows_runtime::remove_runtime_dlls;
#[path = "../build/windows_cuda.rs"]
mod windows_cuda;

use std::fs;

use windows_cuda::{
    cuda_external_dll_names, cuda_runtime_dirs, derive_cuda_external_dll_names,
    discover_cuda_external_dll_names, is_cuda_external_dll_name,
};

#[test]
fn derives_cuda_runtime_dll_names_from_toolkit_major_as_fallback() {
    let cases: &[(&str, &[&str])] = &[
        (
            "13.2",
            &["cudart64_13.dll", "cublas64_13.dll", "cublasLt64_13.dll"],
        ),
        (
            "Cuda compilation tools, release 12.6, V12.6.85",
            &["cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll"],
        ),
        ("unknown", &[]),
    ];

    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(toolkit_version, expected)| {
            let actual = derive_cuda_external_dll_names(toolkit_version);
            let expected = expected.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            (actual != expected).then(|| {
                format!(
                    "toolkit_version {:?}: expected {:?}, got {:?}",
                    toolkit_version, expected, actual
                )
            })
        })
        .collect();

    assert!(
        failures.is_empty(),
        "{} case(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn discovers_cuda_runtime_dlls_from_bin_x64_without_version_assumptions() {
    let root = common::fixture_root_with_files(
        "windows-cuda-layout-tests",
        "bin-x64",
        &[
            "bin/x64/cublasLt64_99.dll",
            "bin/x64/cudart64_99.dll",
            "bin/x64/cublas64_99.dll",
            "bin/x64/nvrtc64_990_0.dll",
        ],
    );

    assert_eq!(
        discover_cuda_external_dll_names(&root),
        vec!["cudart64_99.dll", "cublas64_99.dll", "cublasLt64_99.dll"]
    );
}

/// (name, fixture DLLs present in `bin/` — empty means discovery finds
/// nothing, expected resolved names)
const RESOLVED_CASES: &[(&str, &[&str], &[&str])] = &[
    (
        "prefer-discovered",
        &[
            "bin/cudart64_42.dll",
            "bin/cublas64_42.dll",
            "bin/cublasLt64_42.dll",
        ],
        &["cudart64_42.dll", "cublas64_42.dll", "cublasLt64_42.dll"],
    ),
    (
        "fallback",
        &[],
        &["cudart64_13.dll", "cublas64_13.dll", "cublasLt64_13.dll"],
    ),
    (
        "directory-named-like-a-dll",
        &["bin/x64/cudart64_42.dll/placeholder"],
        &["cudart64_13.dll", "cublas64_13.dll", "cublasLt64_13.dll"],
    ),
];

#[test]
fn resolved_cuda_dll_names_prefer_discovery_then_fall_back_to_toolkit_major() {
    let failures: Vec<String> = RESOLVED_CASES
        .iter()
        .filter_map(|&(name, files, expect)| {
            let root = common::fixture_root_with_files("windows-cuda-layout-tests", name, files);

            let actual = cuda_external_dll_names(Some(&root), "13.2");
            let expected = expect.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            (actual != expected).then(|| format!("{name}: expected {expected:?}, got {actual:?}"))
        })
        .collect();

    assert!(
        failures.is_empty(),
        "{} case(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn cuda_runtime_dirs_include_bin_and_bin_x64_layouts() {
    let root = common::fixture_root("windows-cuda-layout-tests", "runtime-dirs");
    fs::create_dir_all(root.join("bin/x64")).expect("fixture bin/x64 dir should be created");

    assert_eq!(
        cuda_runtime_dirs(&root),
        vec![root.join("bin"), root.join("bin/x64")]
    );
}

#[test]
fn cuda_runtime_dll_filter_accepts_required_runtime_names_only() {
    assert!(is_cuda_external_dll_name("cudart64_13.dll"));
    assert!(is_cuda_external_dll_name("cublas64_13.dll"));
    assert!(is_cuda_external_dll_name("cublasLt64_13.dll"));
    assert!(!is_cuda_external_dll_name("nvrtc64_130_0.dll"));
    assert!(!is_cuda_external_dll_name("cublas64_13.lib"));
    assert!(!is_cuda_external_dll_name("unrelated.dll"));
}

#[test]
fn removes_only_staged_cuda_external_runtime_dlls() {
    let bin = common::fixture_root_with_files(
        "windows-cuda-layout-tests",
        "stale-runtime-dlls",
        &[
            "cudart64_12.dll",
            "cublas64_12.dll",
            "cublasLt64_12.dll",
            "ggml-cuda.dll",
            "nvrtc64_120_0.dll",
        ],
    );

    remove_runtime_dlls(&bin, is_cuda_external_dll_name)
        .expect("stale CUDA runtime DLLs should be removed");

    assert!(!bin.join("cudart64_12.dll").exists());
    assert!(!bin.join("cublas64_12.dll").exists());
    assert!(!bin.join("cublasLt64_12.dll").exists());
    assert!(bin.join("ggml-cuda.dll").is_file());
    assert!(bin.join("nvrtc64_120_0.dll").is_file());
}
