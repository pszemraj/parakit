//! Builds (or locates) the CrispASR C library and tells the linker where it is.
//!
//! Default behavior (with the `bundled` feature on, which is the default):
//!   - Vendored source is at `vendor/CrispASR/`. Cargo must see that submodule
//!     before dependency resolution because the `crispasr` Rust crate is a path
//!     dependency.
//!   - Configure & build via the `cmake` crate. Output is cached in
//!     `OUT_DIR` so subsequent `cargo build` invocations are incremental.
//!   - Backend selection (`cuda` / `metal` / `vulkan`) is driven by Parakit's
//!     own Cargo features. Its local binding manifests have no build scripts.
//!   - Bundles the CMake-resolved static archives into the Rust library.
//!
//! External-library modes (either skips the bundled build):
//!   - `--no-default-features`              : the user takes responsibility for
//!     providing libcrispasr; add `--features daemon` when building the daemon.
//!   - `CRISPASR_LIB_DIR=/path/to/libdir`   : link-search path override.
//!
//! `CRISPASR_SRC_DIR=/path/to/source` changes the bundled native source tree;
//! it does not change the vendored Rust dependencies.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "build/blas.rs"]
mod blas;
#[path = "build/ibus.rs"]
mod ibus;

#[path = "build/native_link.rs"]
mod native_link;
use native_link::cmake_bool;
#[path = "build/native_correctness.rs"]
mod native_correctness;
#[path = "build/openblas_roots.rs"]
mod openblas_roots;
#[path = "build/quantizer.rs"]
mod quantizer;
#[path = "build/static_link.rs"]
mod static_link;
#[path = "build/unix_openblas.rs"]
mod unix_openblas;

#[path = "build/windows_openblas.rs"]
mod windows_openblas;

#[path = "build/windows_artifacts.rs"]
mod windows_artifacts;
#[path = "build/windows_cuda.rs"]
mod windows_cuda;
#[path = "build/windows_manifest.rs"]
mod windows_manifest;
#[path = "build/windows_runtime.rs"]
mod windows_runtime;

fn main() {
    println!("cargo:rerun-if-env-changed=CRISPASR_LIB_DIR");
    println!("cargo:rerun-if-env-changed=CRISPASR_SRC_DIR");
    println!("cargo:rerun-if-env-changed=PARAKIT_BLAS");
    for name in openblas_roots::OPENBLAS_DISCOVERY_ENV_VARS {
        println!("cargo:rerun-if-env-changed={name}");
    }
    println!("cargo:rerun-if-env-changed=PARAKIT_CUDA_ARCHS");
    println!("cargo:rerun-if-env-changed=PARAKIT_BUNDLE_CUDA_DLLS");
    println!("cargo:rerun-if-env-changed=CUDA_PATH");
    println!("cargo:rerun-if-env-changed=VULKAN_SDK");
    println!("cargo:rerun-if-env-changed=BLAS_INCLUDE_DIRS");
    println!("cargo:rerun-if-env-changed=BLAS_LIBRARIES");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/blas.rs");
    println!("cargo:rerun-if-changed=build/ibus.rs");
    println!("cargo:rerun-if-changed=build/quantizer.rs");
    println!("cargo:rerun-if-changed=build/native_link.rs");
    println!("cargo:rerun-if-changed=build/static_link.rs");
    println!("cargo:rerun-if-changed=build/native_correctness.rs");
    println!("cargo:rerun-if-changed=build/native_correctness.cmake");
    println!("cargo:rerun-if-changed=build/native/qwen_correctness.hpp");
    println!("cargo:rerun-if-changed=build/openblas_roots.rs");
    println!("cargo:rerun-if-changed=build/unix_openblas.rs");
    println!("cargo:rerun-if-changed=build/windows_openblas.rs");
    println!("cargo:rerun-if-changed=build/windows_manifest.rs");
    println!("cargo:rerun-if-changed=build/windows_cuda.rs");
    println!("cargo:rerun-if-changed=build/windows_runtime.rs");
    println!("cargo:rerun-if-changed=build/windows_artifacts.rs");

    let bundled = cargo_feature("bundled");
    build_alsa_silencer(cargo_feature("daemon"));
    ibus::build();
    native_link::emit_cpp_runtime();
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    if cargo_feature("quantizer") {
        quantizer::build(&manifest_dir.join("vendor/CrispASR"));
    }
    let source = bundled.then(|| locate_source(&manifest_dir));
    if let Some(src_dir) = &source {
        native_link::build_device_shim(src_dir, env::var_os("CRISPASR_LIB_DIR").is_some());
    }

    // 1. Honor an explicit lib-dir override regardless of feature flags.
    if let Ok(dir) = env::var("CRISPASR_LIB_DIR") {
        native_link::emit_external_search_paths(Some(Path::new(&dir)));
        println!("cargo:rustc-link-lib=dylib=crispasr");
        emit_rpath(Path::new(&dir));
        if bundled {
            println!("cargo:rustc-link-lib=dylib=ggml");
        }
        return;
    }

    // 2. Without `bundled`, resolve the installed library without building it.
    let Some(src_dir) = source else {
        native_link::emit_external_search_paths(None);
        println!("cargo:rustc-link-lib=dylib=crispasr");
        return;
    };

    // 3. Track unmodified inputs. Each corrected source registers its own path.
    for source in [
        "CMakeLists.txt",
        "src/parakeet.cpp",
        "src/core/gguf_loader.cpp",
        "src/core/gguf_file.h",
    ] {
        println!("cargo:rerun-if-changed={}", src_dir.join(source).display());
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let corrected_sources = native_correctness::prepare(&src_dir, &out_dir)
        .unwrap_or_else(|err| panic!("could not prepare CrispASR session corrections: {err}"));
    // 4. Run cmake. The `cmake` crate handles incremental builds, MSVC
    //    detection on Windows, generator selection, parallelism, and
    //    install-step plumbing.
    static_link::request(&out_dir).unwrap_or_else(|err| panic!("CMake link query: {err}"));
    let mut cfg = native_cmake(&src_dir);
    cfg.define(
        "CMAKE_PROJECT_crispasr_INCLUDE",
        manifest_dir.join("build/native_correctness.cmake"),
    )
    .define("PARAKIT_NATIVE_CORRECTNESS_DIR", &corrected_sources)
    .define(
        "PARAKIT_NATIVE_CORRECTNESS_INCLUDE",
        manifest_dir.join("build/native"),
    )
    // parakit is normally built from source for the machine it runs on.
    // Make the CPU policy explicit instead of relying on ggml defaults.
    .define("GGML_NATIVE", "ON")
    .define("GGML_CPU_ALL_VARIANTS", "OFF")
    .define("GGML_OPENMP", "ON")
    .define("GGML_CPU_REPACK", "ON")
    .define("GGML_BACKEND_DL", "OFF")
    // Optional conversion tools are installed separately on PATH.
    .define("CRISPASR_BUILD_TESTS", "OFF")
    .define("CRISPASR_BUILD_EXAMPLES", "OFF")
    .define("CMAKE_INSTALL_RPATH", "")
    .define("CMAKE_BUILD_WITH_INSTALL_RPATH", "OFF")
    .define("CMAKE_INSTALL_RPATH_USE_LINK_PATH", "OFF");

    let accelerators = AcceleratorConfig::from_env();

    let blas_dlls = blas::configure(&mut cfg);
    native_link::configure_pcm_runtime(&mut cfg);
    cfg.define("GGML_CUDA", cmake_bool(accelerators.cuda_enabled));
    if accelerators.cuda_enabled {
        cfg.define("GGML_CUDA_NCCL", "OFF");
        if let Some(archs) = accelerators.cuda_archs_request.as_ref() {
            cfg.define("CMAKE_CUDA_ARCHITECTURES", archs);
        }
    }
    cfg.define("GGML_VULKAN", cmake_bool(accelerators.vulkan_enabled));
    if accelerators.metal_enabled {
        if target_is_apple() {
            cfg.define("GGML_METAL", "ON");
            cfg.define("GGML_METAL_EMBED_LIBRARY", "ON");
        } else if accelerators.cuda_enabled || accelerators.vulkan_enabled {
            cfg.define("GGML_METAL", "OFF");
            println!(
                "cargo:warning=ignoring unsupported metal feature on non-Apple target during multi-backend build"
            );
        } else {
            panic!("the metal feature is only supported on Apple targets");
        }
    } else {
        cfg.define("GGML_METAL", "OFF");
    }

    let install_dir = cfg.build();
    let build_dir = install_dir.join("build");
    let cache = read_cmake_cache(&build_dir.join("CMakeCache.txt"));
    emit_build_report(&build_dir, &cache, &accelerators);

    // CMake supplies every archive and external runtime in the consumer graph.
    static_link::emit(&install_dir, target_is_windows())
        .unwrap_or_else(|err| panic!("CMake static linkage: {err}"));
    if target_is_windows() {
        windows_artifacts::prepare_windows_artifacts(
            &install_dir.join("bin"),
            &blas_dlls,
            &accelerators,
            cache.get("CMAKE_CUDA_ARCHITECTURES").map(String::as_str),
        );
    }
}

fn build_alsa_silencer(daemon_enabled: bool) {
    if !target_is_linux() || !daemon_enabled {
        return;
    }

    let shim = "src/daemon/audio/alsa_silence.c";
    println!("cargo:rerun-if-changed={shim}");
    cc::Build::new()
        .file(shim)
        .warnings(true)
        .compile("parakit_alsa_silence");
    println!("cargo:rustc-link-lib=asound");
}

fn emit_build_report(
    build_dir: &Path,
    cache: &BTreeMap<String, String>,
    accelerators: &AcceleratorConfig,
) {
    for key in [
        "CMAKE_BUILD_TYPE",
        "GGML_NATIVE",
        "GGML_CPU_ALL_VARIANTS",
        "GGML_OPENMP",
        "GGML_CPU_REPACK",
        "GGML_BACKEND_DL",
        "GGML_BLAS",
        "GGML_BLAS_VENDOR",
        "CRISPASR_MEL_BLAS",
        "GGML_LLAMAFILE",
        "CRISPASR_OPUS",
        "CRISPASR_AMR",
        "COHERE_MKL",
        "GGML_CUDA",
        "GGML_VULKAN",
        "GGML_METAL",
        "GGML_METAL_EMBED_LIBRARY",
        "CMAKE_CUDA_ARCHITECTURES",
        "CMAKE_CUDA_COMPILER",
        "CMAKE_CXX_FLAGS_RELEASE",
    ] {
        if let Some(value) = cache.get(key) {
            println!("cargo:rustc-env=PARAKIT_BUILD_{key}={value}");
        }
    }

    if let Some(flags) = read_cpu_flags(build_dir) {
        println!("cargo:rustc-env=PARAKIT_BUILD_CPU_FLAGS={flags}");
    } else if target_is_windows() {
        println!("cargo:rustc-env=PARAKIT_BUILD_CPU_FLAGS=unavailable on Windows CMake generator");
    } else {
        println!(
            "cargo:warning=could not read ggml CPU flags from {}",
            build_dir.display()
        );
    }

    if accelerators.cuda_enabled {
        let cuda_archs_request = accelerators
            .cuda_archs_request
            .as_deref()
            .unwrap_or("native");
        println!("cargo:rustc-env=PARAKIT_BUILD_CUDA_ARCHS_REQUEST={cuda_archs_request}");

        match accelerators.cuda_toolkit_version.as_deref() {
            Some(version) => {
                println!("cargo:rustc-env=PARAKIT_BUILD_CUDA_TOOLKIT_VERSION={version}");
            }
            None => {
                println!(
                    "cargo:warning=could not determine CUDA Toolkit version from nvcc --version"
                );
                println!("cargo:rustc-env=PARAKIT_BUILD_CUDA_TOOLKIT_VERSION=unknown");
            }
        }
    }

    if accelerators.vulkan_enabled {
        let sdk = accelerators
            .vulkan_sdk_version
            .as_deref()
            .unwrap_or("unknown");
        println!("cargo:rustc-env=PARAKIT_BUILD_VULKAN_SDK={sdk}");
    }
}

fn native_cmake(source: &Path) -> cmake::Config {
    let mut cfg = cmake::Config::new(source);
    cfg.profile("Release")
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("GGML_BUILD_TESTS", "OFF")
        .define("GGML_BUILD_EXAMPLES", "OFF")
        // Keep the selected compiler wrapper without a second cache launcher.
        .define("GGML_CCACHE", "OFF");

    if target_is_msvc() {
        // The cmake crate sets Visual Studio flags for /MD vs /MT. Restore
        // Release optimization explicitly so ggml does not lose /O2.
        const FLAGS: &str = "/O2 /Ob2 /DNDEBUG /MD /utf-8 /W0";
        cfg.define("CMAKE_C_FLAGS_RELEASE", FLAGS)
            .define("CMAKE_CXX_FLAGS_RELEASE", FLAGS)
            .define("CMAKE_ASM_FLAGS_RELEASE", FLAGS);
    }
    cfg
}

struct AcceleratorConfig {
    cuda_enabled: bool,
    metal_enabled: bool,
    vulkan_enabled: bool,
    cuda_archs_request: Option<String>,
    cuda_toolkit_version: Option<String>,
    vulkan_sdk_version: Option<String>,
}

impl AcceleratorConfig {
    fn from_env() -> Self {
        let cuda_enabled = cargo_feature("cuda");
        let vulkan_enabled = cargo_feature("vulkan");
        let cuda_archs_request = env::var("PARAKIT_CUDA_ARCHS")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        Self {
            cuda_enabled,
            metal_enabled: cargo_feature("metal"),
            vulkan_enabled,
            cuda_archs_request,
            cuda_toolkit_version: cuda_enabled.then(detect_cuda_toolkit_version).flatten(),
            vulkan_sdk_version: vulkan_enabled.then(vulkan_sdk_version).flatten(),
        }
    }
}

fn read_cmake_cache(path: &Path) -> BTreeMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        println!(
            "cargo:warning=could not read CMake cache at {}; build diagnostics will be sparse",
            path.display()
        );
        return BTreeMap::new();
    };

    let mut values = BTreeMap::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let Some((key_with_type, value)) = line.split_once('=') else {
            continue;
        };
        let key = key_with_type
            .split_once(':')
            .map_or(key_with_type, |(key, _)| key);
        values.insert(key.to_string(), value.to_string());
    }
    values
}

fn read_cpu_flags(build_dir: &Path) -> Option<String> {
    let flags_path = build_dir.join("ggml/src/CMakeFiles/ggml-cpu.dir/flags.make");
    let text = std::fs::read_to_string(flags_path).ok()?;
    let mut cxx_flags = None;
    let mut c_flags = None;
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(" = ") {
            match key {
                "CXX_FLAGS" => cxx_flags = Some(value),
                "C_FLAGS" => c_flags = Some(value),
                _ => {}
            }
        }
    }

    let flags = cxx_flags.or(c_flags)?;
    Some(summarize_cpu_flags(flags))
}

fn detect_cuda_toolkit_version() -> Option<String> {
    let output = Command::new("nvcc").arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let Some((_, after_release)) = line.split_once("release ") else {
            continue;
        };
        let version = after_release
            .split(|ch: char| ch == ',' || ch.is_whitespace())
            .find(|part| !part.is_empty())?;
        return Some(version.to_string());
    }
    None
}

fn vulkan_sdk_version() -> Option<String> {
    let raw = env::var("VULKAN_SDK").ok()?;
    let path = PathBuf::from(&raw);
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or(Some(raw))
}

fn summarize_cpu_flags(flags: &str) -> String {
    let interesting = [
        "-O3",
        "-march=native",
        "-fopenmp",
        "-mavx512bf16",
        "-mavx512vnni",
        "-mavx512f",
        "-mavx2",
        "-mfma",
        "-mf16c",
        "-mbmi2",
        "-mavx",
        "-msse4.2",
        "/arch:AVX512",
        "/arch:AVX2",
        "/arch:AVX",
        "/arch:SSE4.2",
    ];
    let mut found = Vec::new();
    for flag in interesting {
        if flags.split_whitespace().any(|part| part == flag) {
            found.push(flag);
        }
    }
    if found.is_empty() {
        "none detected".to_string()
    } else {
        found.join(" ")
    }
}

/// Returns true if the named cargo feature is enabled.
fn cargo_feature(name: &str) -> bool {
    env::var(format!(
        "CARGO_FEATURE_{}",
        name.to_uppercase().replace('-', "_")
    ))
    .is_ok()
}

fn target_is_apple() -> bool {
    matches!(
        env::var("CARGO_CFG_TARGET_OS").unwrap_or_default().as_str(),
        "macos" | "ios"
    )
}

fn target_is_windows() -> bool {
    env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows"
}

fn target_is_msvc() -> bool {
    target_is_windows() && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
}

fn target_is_linux() -> bool {
    env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "linux"
}

/// Find the CrispASR source. Order:
///   1. CRISPASR_SRC_DIR (explicit override)
///   2. vendor/CrispASR (git submodule)
///   3. Fail with actionable error
///
/// In normal builds Cargo resolves the `crispasr` path dependency before this
/// function can run, so a completely missing submodule still has to be fixed
/// with `git submodule update --init --recursive`.
fn locate_source(manifest_dir: &Path) -> PathBuf {
    if let Ok(d) = env::var("CRISPASR_SRC_DIR") {
        let p = PathBuf::from(d);
        if p.join("CMakeLists.txt").is_file() {
            return p;
        }
        panic!(
            "CRISPASR_SRC_DIR={} does not contain CMakeLists.txt",
            p.display()
        );
    }

    let vendored = manifest_dir.join("vendor/CrispASR");
    if vendored.join("CMakeLists.txt").is_file() {
        return vendored;
    }

    panic!(
        "\n\
         parakit build.rs: cannot find CrispASR source.\n\
         \n\
         Pick one of:\n\
           1. Initialize the submodule:\n\
                git submodule update --init --recursive\n\
           2. Vendor a checkout manually:\n\
                git clone https://github.com/CrispStrobe/CrispASR vendor/CrispASR\n\
           3. Point at an existing checkout:\n\
                CRISPASR_SRC_DIR=/path/to/CrispASR cargo build\n\
           4. Use a system-installed library and skip the bundled build:\n\
                cargo build --no-default-features --features daemon\n\
              (or set CRISPASR_LIB_DIR=/path/to/libdir to override the search path)\n"
    );
}

/// Tell the linker to bake `dir` into the binary's rpath.
/// Used only for an explicitly selected external shared library. On Linux/BSD,
/// DT_RPATH applies transitively to its sibling shared dependencies.
///
/// macOS: @rpath/install_name resolution is naturally transitive via the
/// dyld machinery; rpath alone is sufficient.
/// Windows: rpath is a Unix concept; DLL resolution happens differently
/// (PATH or alongside the .exe). We document this in the README.
fn emit_rpath(dir: &Path) {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    match target_os.as_str() {
        "linux" | "freebsd" | "netbsd" | "openbsd" | "dragonfly" => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
            println!("cargo:rustc-link-arg=-Wl,--disable-new-dtags");
        }
        "macos" | "ios" => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
        }
        _ => {
            // Windows / WASM / other — no-op.
        }
    }
}
