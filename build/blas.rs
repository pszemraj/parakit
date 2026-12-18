//! BLAS provider selection and CMake configuration for bundled inference.

use super::native_link::cmake_bool;
use super::openblas_roots::{configured_openblas_roots, conventional_openblas_roots, env_path};
use super::unix_openblas::{find_unix_openblas_in, UnixOpenBlas};
use super::windows_openblas::{find_windows_openblas, WindowsOpenBlas, WindowsOpenBlasImportKind};
use super::{target_is_apple, target_is_linux, target_is_windows};
use std::env;
use std::path::PathBuf;
use std::process::Command;

enum Provider {
    Off,
    Generic,
    Accelerate,
    Mkl,
    // CMake or pkg-config can resolve OpenBLAS without a known prefix.
    OpenBlas(Option<Install>),
}

enum Install {
    Windows(WindowsOpenBlas),
    Unix(UnixOpenBlas),
}

/// Configure the selected BLAS provider and its library and header paths.
///
/// # Returns
///
/// Runtime DLLs to stage for an automatically located Windows installation.
///
/// # Panics
///
/// Reports unsupported provider names, incompatible targets and unusable
/// required OpenBLAS installations.
pub(super) fn configure(cfg: &mut cmake::Config) -> Vec<PathBuf> {
    let request = env::var("PARAKIT_BLAS").ok();
    let include = env::var("BLAS_INCLUDE_DIRS").ok();
    let libraries = env::var("BLAS_LIBRARIES").ok();
    let manual = include.is_some() && libraries.is_some();
    let provider = select(request.as_deref().unwrap_or("auto"), manual);
    let (name, vendor) = match provider {
        Provider::Off => ("off", None),
        Provider::Generic => ("generic", Some("Generic")),
        Provider::Accelerate => ("accelerate", Some("Apple")),
        Provider::Mkl => ("mkl", Some("Intel10_64lp")),
        Provider::OpenBlas(_) => ("openblas", Some("OpenBLAS")),
    };

    let enabled = cmake_bool(vendor.is_some());
    cfg.define("GGML_BLAS", enabled)
        .define("CRISPASR_MEL_BLAS", enabled)
        .define("CRISPASR_CPU_BLAS", enabled)
        .define("COHERE_MKL", cmake_bool(matches!(provider, Provider::Mkl)));
    println!("cargo:rustc-env=PARAKIT_BUILD_BLAS_SELECTED={name}");
    if let Some(request) = request {
        println!("cargo:warning=parakit build: PARAKIT_BLAS={request} selected {name}");
    }
    let Some(vendor) = vendor else {
        return Vec::new();
    };
    cfg.define("GGML_BLAS_VENDOR", vendor);
    if matches!(provider, Provider::Mkl) {
        cfg.define("BLA_VENDOR", vendor);
    }

    // A complete override also opts out of copying DLLs from a discovered
    // prefix. With a partial override the other path still comes from discovery.
    let mut dlls = Vec::new();
    if manual {
        println!(
            "cargo:warning=parakit build: using explicit BLAS_INCLUDE_DIRS and BLAS_LIBRARIES"
        );
    } else if let Provider::OpenBlas(Some(install)) = provider {
        let (label, root, headers, library) = match install {
            Install::Windows(found) => {
                dlls = found.runtime_dlls;
                (
                    "Windows OpenBLAS",
                    found.root,
                    found.include_dir,
                    found.import_lib,
                )
            }
            Install::Unix(found) => ("OpenBLAS", found.root, found.include_dir, found.library),
        };
        cfg.define("BLAS_LIBRARIES", library.to_string_lossy().as_ref())
            .define("BLAS_INCLUDE_DIRS", headers.to_string_lossy().as_ref());
        println!(
            "cargo:warning=parakit build: using {label} at {}",
            root.display()
        );
    }
    if let Some(include) = include {
        cfg.define("BLAS_INCLUDE_DIRS", include);
    }
    if let Some(libraries) = libraries {
        cfg.define("BLAS_LIBRARIES", libraries);
    }
    dlls
}

fn select(request: &str, manual: bool) -> Provider {
    match request.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" | "none" | "off" => Provider::Off,
        "auto" if target_is_apple() => Provider::Accelerate,
        "auto" => discover(false, manual),
        "openblas" => discover(true, manual),
        "mkl" | "intel" | "intel-mkl" => Provider::Mkl,
        "accelerate" | "apple" if target_is_apple() => Provider::Accelerate,
        "accelerate" | "apple" => panic!("PARAKIT_BLAS=accelerate is only supported on Apple targets"),
        "1" | "true" | "yes" | "on" | "blas" | "generic" | "system" => Provider::Generic,
        other => panic!(
            "unsupported PARAKIT_BLAS={other}. Use off, auto, openblas, mkl, accelerate, or generic."
        ),
    }
}

fn discover(explicit_openblas: bool, manual: bool) -> Provider {
    let windows = target_is_windows();
    let probe_prefixes = windows || target_is_linux();
    if probe_prefixes {
        if let Some(root) = env_path("PARAKIT_OPENBLAS_ROOT") {
            if let Some(install) = find_install(std::slice::from_ref(&root), windows) {
                return Provider::OpenBlas(Some(install));
            }
            let (platform, expected) = if windows {
                ("Windows", "cblas.h under include/ or include/openblas/, a target-compatible import lib under lib/, and a runtime DLL under bin/")
            } else {
                (
                    "Unix",
                    "cblas.h under include/ and libopenblas under lib/ or lib64/",
                )
            };
            if explicit_openblas && !manual {
                panic!("PARAKIT_OPENBLAS_ROOT is set but does not contain a usable {platform} OpenBLAS install. Expected {expected}.");
            }
            println!(
                "cargo:warning=parakit build: PARAKIT_OPENBLAS_ROOT={} is not a usable {platform} OpenBLAS layout",
                root.display()
            );
        }
        if let Some(install) = find_install(&configured_openblas_roots(windows), windows) {
            return Provider::OpenBlas(Some(install));
        }
    }

    // Linux prefers pkg-config over unmanaged prefixes. Windows needs the
    // import library and DLLs together and never consults pkg-config.
    if !explicit_openblas && !windows {
        if pkg_config_exists("mkl-sdl") {
            return Provider::Mkl;
        }
        if pkg_config_exists("openblas") || pkg_config_exists("openblas64") {
            return Provider::OpenBlas(None);
        }
    }
    if probe_prefixes {
        if let Some(install) = find_install(&conventional_openblas_roots(windows), windows) {
            return Provider::OpenBlas(Some(install));
        }
    }

    if explicit_openblas {
        if windows && !manual {
            panic!(
                "PARAKIT_BLAS=openblas requested Windows OpenBLAS, but no usable target-compatible install was found. \
                 Set PARAKIT_OPENBLAS_ROOT to a prefix containing include/, lib/, and bin/, \
                 install OpenBLAS in a conventional Conda, CMake, or vcpkg prefix, \
                 or provide BLAS_INCLUDE_DIRS and BLAS_LIBRARIES."
            );
        }
        return Provider::OpenBlas(None);
    }
    if windows {
        println!("cargo:warning=parakit build: PARAKIT_BLAS=auto found no bundleable Windows OpenBLAS in configured or conventional prefixes; skipping pkg-config BLAS and building without BLAS");
    } else {
        println!("cargo:warning=parakit build: PARAKIT_BLAS=auto found no MKL/OpenBLAS pkg-config metadata or usable OpenBLAS prefix; building without BLAS");
    }
    Provider::Off
}

fn find_install(roots: &[PathBuf], windows: bool) -> Option<Install> {
    if !windows {
        return find_unix_openblas_in(roots).map(Install::Unix);
    }
    let kind = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        WindowsOpenBlasImportKind::Gnu
    } else {
        WindowsOpenBlasImportKind::Msvc
    };
    roots
        .iter()
        .find_map(|root| find_windows_openblas(root, kind))
        .map(Install::Windows)
}

fn pkg_config_exists(package: &str) -> bool {
    Command::new("pkg-config")
        .args(["--exists", package])
        .status()
        .is_ok_and(|status| status.success())
}
