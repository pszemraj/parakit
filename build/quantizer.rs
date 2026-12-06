//! Native build for the optional CrispASR quantizer executable.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use super::{configure_windows_msvc_release, target_is_windows};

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
        main.clone(),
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
    let mut cfg = cmake::Config::new(&ggml);
    cfg.out_dir(&out)
        .profile("Release")
        .cflag(&name_flag)
        .cxxflag(&name_flag)
        .define("CMAKE_ARCHIVE_OUTPUT_DIRECTORY_RELEASE", &out)
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("GGML_CPU", "OFF")
        .define("GGML_OPENMP", "OFF")
        .define("GGML_METAL", "OFF")
        .define("GGML_BLAS", "OFF")
        .define("GGML_CCACHE", "OFF")
        .define("GGML_BUILD_EXAMPLES", "OFF")
        .define("GGML_BUILD_TESTS", "OFF")
        .build_target("ggml-base");
    configure_windows_msvc_release(&mut cfg);
    cfg.build();

    let msvc = target_is_windows() && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let entry = if msvc {
        let entry = "build/native/quantizer_windows.cpp";
        println!("cargo:rerun-if-changed={entry}");
        PathBuf::from(entry)
    } else {
        main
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
        .include(examples)
        .file(entry)
        .file(common)
        .out_dir(&link_dir)
        .cargo_metadata(false)
        .compile("parakit_quantizer");
    println!("cargo:rustc-link-search=native={}", link_dir.display());
}
