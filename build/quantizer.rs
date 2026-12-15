//! Native build for the optional CrispASR quantizer executable.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use super::{
    native_cmake,
    native_correctness::{prepare_source, replace_once},
    target_is_msvc,
};

/// Build the quantizer and expose its archives to the Rust binary target.
///
/// # Arguments
///
/// * `src` - Path to the pinned CrispASR source tree.
///
/// # Panics
///
/// Reports a build error when the native toolchain cannot compile the quantizer.
pub(super) fn build(src: &Path) {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("quantizer");
    let ggml = src.join("ggml");
    let examples = src.join("examples");
    let main = examples.join("crispasr-quantize/main.cpp");
    let common = examples.join("common-ggml.cpp");
    for input in [
        common.clone(),
        examples.join("common.h"),
        examples.join("common-ggml.h"),
        ggml.join("CMakeLists.txt"),
        ggml.join("include"),
        ggml.join("src"),
    ] {
        println!("cargo:rerun-if-changed={}", input.display());
    }

    // The upstream quantizer only uses ggml-base. Build it independently of
    // inference so the add-on works with any installed Parakit backend.
    // Match the tensor name width in CrispASR's top-level CMake build.
    const GGML_MAX_NAME: &str = "128";
    let name_flag = format!("-DGGML_MAX_NAME={GGML_MAX_NAME}");
    let mut cfg = native_cmake(&ggml);
    cfg.out_dir(&out)
        .cflag(&name_flag)
        .cxxflag(&name_flag)
        .define("CMAKE_ARCHIVE_OUTPUT_DIRECTORY_RELEASE", &out)
        .define("GGML_CPU", "OFF")
        .define("GGML_OPENMP", "OFF")
        .define("GGML_METAL", "OFF")
        .define("GGML_BLAS", "OFF")
        .build_target("ggml-base");
    cfg.build();

    let corrected_main = out.join("quantizer.cpp");
    prepare_source(&main, &corrected_main, patch_quantizer_source)
        .unwrap_or_else(|err| panic!("could not prepare the native quantizer: {err}"));

    let msvc = target_is_msvc();
    let entry = if msvc {
        let entry = "build/native/quantizer_windows.cpp";
        println!("cargo:rerun-if-changed={entry}");
        PathBuf::from(entry)
    } else {
        corrected_main
    };

    // Cargo publishes native search paths to every package target. Expose
    // only a distinct archive name so it cannot shadow inference's ggml-base.
    let link_dir = out.join("link");
    fs::create_dir_all(&link_dir).expect("create quantizer link directory");
    let (base_archive, quantizer_archive) = if msvc {
        ("ggml-base.lib", "parakit_quantizer_ggml.lib")
    } else {
        ("libggml-base.a", "libparakit_quantizer_ggml.a")
    };
    fs::copy(out.join(base_archive), link_dir.join(quantizer_archive))
        .expect("copy quantizer GGML archive to the link directory");

    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .define("GGML_MAX_NAME", Some(GGML_MAX_NAME))
        .include(ggml.join("include"))
        .include(&out)
        .include(examples)
        .file(entry)
        .file(common)
        .out_dir(&link_dir)
        .cargo_metadata(false)
        .compile("parakit_quantizer");
    println!("cargo:rustc-link-search=native={}", link_dir.display());
}

/// Keep the file identity checks on the same UTF-8 paths used by ggml_fopen.
///
/// # Errors
///
/// Reports missing or duplicate path checks in the pinned quantizer.
fn patch_quantizer_source(source: &str) -> Result<String, String> {
    let source = replace_once(
        source,
        "std::filesystem::exists(fname_out, path_error)",
        "std::filesystem::exists(std::filesystem::u8path(fname_out), path_error)",
        "quantizer output path",
    )?;
    replace_once(
        &source,
        "std::filesystem::equivalent(fname_inp, fname_out, path_error)",
        "std::filesystem::equivalent(std::filesystem::u8path(fname_inp), std::filesystem::u8path(fname_out), path_error)",
        "quantizer file identity comparison",
    )
}
