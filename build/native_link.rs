//! Native linker directives supplied by Parakit instead of crispasr-sys.

use std::env;
use std::path::Path;

/// Convert a Rust boolean into a CMake option value.
///
/// # Returns
/// `ON` for true and `OFF` for false.
pub(crate) const fn cmake_bool(enabled: bool) -> &'static str {
    if enabled {
        "ON"
    } else {
        "OFF"
    }
}

/// Link the platform C++ runtime used by the CrispASR native library.
pub(crate) fn emit_cpp_runtime() {
    match env::var("CARGO_CFG_TARGET_OS").unwrap_or_default().as_str() {
        "linux" => println!("cargo:rustc-link-lib=dylib=stdc++"),
        "macos" => println!("cargo:rustc-link-lib=dylib=c++"),
        _ => {}
    }
}

/// Emit the explicit external library directory followed by system prefixes.
///
/// # Arguments
///
/// * `explicit_dir` - Optional `CRISPASR_LIB_DIR` override to search first.
pub(crate) fn emit_external_search_paths(explicit_dir: Option<&Path>) {
    if let Some(dir) = explicit_dir {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    for dir in [
        "/opt/homebrew/lib",
        "/usr/local/lib",
        "/usr/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
    ] {
        if Path::new(dir).is_dir() {
            println!("cargo:rustc-link-search=native={dir}");
        }
    }
}

/// Link ggml directly when its device registry is used by the bundled build.
///
/// # Arguments
///
/// * `bundled` - Whether bundled device enumeration is compiled.
pub(crate) fn emit_direct_ggml_link_if_bundled(bundled: bool) {
    if bundled {
        println!("cargo:rustc-link-lib=dylib=ggml");
    }
}

/// Configure the raw-PCM runtime without optional file-decoder dependencies.
///
/// # Arguments
///
/// * `cfg` - CrispASR native build configuration.
/// * `blas_enabled` - Whether Parakit's selected BLAS policy enables BLAS.
pub(crate) fn configure_pcm_runtime(cfg: &mut cmake::Config, blas_enabled: bool) {
    cfg.define("CRISPASR_OPUS", "OFF")
        .define("CRISPASR_AMR", "OFF")
        .define("CRISPASR_MEL_BLAS", cmake_bool(blas_enabled))
        .define("CRISPASR_CPU_BLAS", cmake_bool(blas_enabled));
}

/// Compile the device adapter against the selected native ggml headers.
///
/// # Arguments
///
/// * `src_dir` - CrispASR source tree selected by the bundled build.
/// * `shared` - Whether an external shared library supplies ggml.
pub(crate) fn build_device_shim(src_dir: &Path, shared: bool) {
    let shim = "build/native/ggml_device_shim.cpp";
    println!("cargo:rerun-if-changed={shim}");
    for header in [
        "include/ggml.h",
        "include/ggml-backend.h",
        "src/ggml-backend-impl.h",
    ] {
        println!(
            "cargo:rerun-if-changed={}",
            src_dir.join("ggml").join(header).display()
        );
    }
    let mut build = cc::Build::new();
    if shared {
        build.define("GGML_SHARED", None);
    }
    build
        .cpp(true)
        .std("c++17")
        .include(src_dir.join("ggml/include"))
        .include(src_dir.join("ggml/src"))
        .file(shim)
        .compile("parakit_ggml_device");
}
