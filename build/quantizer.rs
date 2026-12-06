//! Native build for the optional CrispASR quantizer executable.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use super::{configure_windows_msvc_release, native_correctness::replace_once, target_is_windows};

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

    let source = fs::read_to_string(&main).expect("read pinned quantizer source");
    let patched = patch_quantizer_source(&source)
        .unwrap_or_else(|err| panic!("could not prepare the native quantizer: {err}"));
    let corrected_main = out.join("quantizer.cpp");
    fs::write(&corrected_main, format!("#include <filesystem>\n{patched}"))
        .expect("write corrected quantizer source");

    let msvc = target_is_windows() && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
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

/// Reject in-place quantization and backport output error handling from CrispASR 586eb2b946.
///
/// # Errors
///
/// Reports missing or duplicate anchors in the pinned writer.
fn patch_quantizer_source(source: &str) -> Result<String, String> {
    let source = replace_once(
        &source.replace("\r\n", "\n"),
        "    const std::string fname_out = pos[1];",
        r#"    const std::string fname_out = pos[1];
    std::error_code ec;
    if (std::filesystem::equivalent(std::filesystem::u8path(fname_inp),
                                    std::filesystem::u8path(fname_out), ec)) {
        fprintf(stderr, "input and output refer to the same file; choose a different output path\n");
        return 1;
    }"#,
        "quantizer input and output paths",
    )?;
    let source = replace_once(
        &source,
        "    fwrite(meta_data.data(), 1, meta_size, fout);",
        "    const bool placeholder_written = fwrite(meta_data.data(), 1, meta_size, fout) == meta_size;",
        "quantizer metadata placeholder",
    )?;
    let source = replace_once(
        &source,
        "    int n_quantized = 0;\n\n    for (int i = 0; i < n_tensors; i++) {",
        "    int n_quantized = 0;\n\n    for (int i = 0; i < n_tensors && placeholder_written && !ferror(fout); i++) {",
        "quantizer tensor writes",
    )?;
    let source = replace_once(
        &source,
        "    if (n_quantized == 0) {",
        r#"    // A payload or padding write can fail before the final flush.
    bool written = placeholder_written && !ferror(fout) && fflush(fout) == 0 &&
                   fseek(fout, 0, SEEK_SET) == 0;
    if (written) {
        gguf_get_meta_data(ctx_out, meta_data.data());
        written = fwrite(meta_data.data(), 1, meta_size, fout) == meta_size && !ferror(fout);
    }
    // fclose also flushes buffered metadata and consumes the stream on error.
    if (fclose(fout) != 0)
        written = false;
    fclose(fin);
    gguf_free(ctx_in);
    gguf_free(ctx_out);
    ggml_free(ctx_in_ggml);
    ggml_free(ctx_scratch);
    if (!written) {
        fprintf(stderr, "%s: failed to write output '%s'\n", __func__, fname_out.c_str());
        return false;
    }

    if (n_quantized == 0) {"#,
        "quantizer check output before reporting success",
    )?;
    replace_once(
        &source,
        r#"    // Rewrite metadata header. Since tensor types were set correctly in
    // the first pass (before gguf_add_tensor), meta_size should be stable.
    fflush(fout);
    fseek(fout, 0, SEEK_SET);
    gguf_get_meta_data(ctx_out, meta_data.data());
    size_t written = fwrite(meta_data.data(), 1, meta_size, fout);
    fflush(fout);
    printf("%s: metadata rewrite: %zu / %zu bytes at offset 0, magic=0x%08x\n", __func__, written, meta_size,
           *(uint32_t*)meta_data.data());

    fclose(fin);
    fclose(fout);
    gguf_free(ctx_in);
    gguf_free(ctx_out);
    ggml_free(ctx_in_ggml);
    ggml_free(ctx_scratch);"#,
        r#"    printf("%s: metadata rewrite: %zu / %zu bytes at offset 0, magic=0x%08x\n", __func__, meta_size, meta_size,
           *(uint32_t*)meta_data.data());"#,
        "quantizer metadata finalization",
    )
}
