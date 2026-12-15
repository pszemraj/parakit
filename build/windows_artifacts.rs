//! Windows native artifact staging used by the build script.

use super::{manual_blas_path_overrides_are_set, AcceleratorConfig, BlasConfig, OpenBlasInstall};
use crate::windows_cuda::{cuda_external_dll_names, cuda_runtime_dirs, is_cuda_external_dll_name};
use crate::windows_manifest::{Accelerator, CudaManifest, RuntimeManifest, VulkanManifest};
use crate::windows_openblas::is_known_openblas_runtime_dll;
use crate::windows_runtime::{dll_names, remove_runtime_dlls};
use std::env;
use std::path::{Path, PathBuf};

/// File name for the runtime manifest colocated with `parakit.exe`.
const RUNTIME_MANIFEST: &str = "parakit-runtime-manifest.json";

/// Stage external Windows runtimes and their manifest inside OUT_DIR.
///
/// # Arguments
///
/// * `bin_dir` - Destination for runtime DLLs and the manifest.
/// * `blas` - Resolved BLAS selection and installation details.
/// * `accelerators` - Enabled accelerator backends and detected versions.
/// * `cuda_archs` - Effective CUDA architectures from the CMake cache.
///
/// # Panics
///
/// Panics when required CrispASR artifacts are missing or an artifact cannot
/// be copied or written.
pub(crate) fn prepare_windows_artifacts(
    bin_dir: &Path,
    blas: &BlasConfig,
    accelerators: &AcceleratorConfig,
    cuda_archs: Option<&str>,
) {
    std::fs::create_dir_all(bin_dir).unwrap_or_else(|err| {
        panic!(
            "failed to create Windows runtime DLL dir {}: {err}",
            bin_dir.display()
        )
    });

    remove_runtime_dlls(bin_dir, |name| {
        is_known_openblas_runtime_dll(name) || is_cuda_external_dll_name(name)
    })
    .unwrap_or_else(|err| {
        panic!(
            "failed to remove stale runtime DLLs from {}: {err}",
            bin_dir.display()
        )
    });
    let cuda_manifest = cuda_manifest(bin_dir, accelerators, cuda_archs);
    let vulkan_manifest = vulkan_manifest(accelerators);

    copy_optional_windows_blas_runtime(bin_dir, blas);
    write_windows_runtime_manifest(bin_dir, accelerators, cuda_manifest, vulkan_manifest);
}

fn copy_optional_windows_blas_runtime(bin_dir: &Path, blas: &BlasConfig) {
    let Some(OpenBlasInstall::Windows(openblas)) = &blas.openblas_install else {
        return;
    };
    if manual_blas_path_overrides_are_set() {
        return;
    }
    for path in &openblas.runtime_dlls {
        let Some(name) = path.file_name() else {
            continue;
        };
        let dest = bin_dir.join(name);
        copy_file_or_panic(path, &dest, "Windows OpenBLAS runtime DLL");
    }
}

fn cuda_manifest(
    bin_dir: &Path,
    accelerators: &AcceleratorConfig,
    cuda_archs: Option<&str>,
) -> Option<CudaManifest> {
    if !accelerators.cuda_enabled {
        return None;
    }

    let toolkit_version = accelerators
        .cuda_toolkit_version
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    let architectures = cuda_archs
        .filter(|value| !value.is_empty())
        .or(accelerators.cuda_archs_request.as_deref())
        .unwrap_or("native")
        .to_owned();
    let cuda_path = env::var_os("CUDA_PATH").map(PathBuf::from);
    let external_dlls = cuda_external_dll_names(cuda_path.as_deref(), &toolkit_version);
    let external_dlls_bundled = env_flag_enabled("PARAKIT_BUNDLE_CUDA_DLLS");
    if external_dlls_bundled {
        copy_cuda_external_dlls(bin_dir, cuda_path.as_deref(), &external_dlls);
    }

    Some(CudaManifest {
        toolkit_version,
        architectures,
        external_dlls,
        external_dlls_bundled,
    })
}

fn vulkan_manifest(accelerators: &AcceleratorConfig) -> Option<VulkanManifest> {
    if !accelerators.vulkan_enabled {
        return None;
    }

    Some(VulkanManifest {
        sdk_version: accelerators
            .vulkan_sdk_version
            .clone()
            .unwrap_or_else(|| "unknown".to_string()),
        external_dlls: vec!["vulkan-1.dll".to_string()],
        external_dlls_bundled: false,
    })
}

fn env_flag_enabled(name: &str) -> bool {
    env::var(name)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn copy_cuda_external_dlls(bin_dir: &Path, cuda_path: Option<&Path>, names: &[String]) {
    let runtime_dirs = cuda_path.map(cuda_runtime_dirs).unwrap_or_default();
    if runtime_dirs.is_empty() {
        panic!("PARAKIT_BUNDLE_CUDA_DLLS=1 requires CUDA_PATH to point at a CUDA Toolkit install");
    }
    for name in names {
        let source = runtime_dirs
            .iter()
            .map(|runtime_dir| runtime_dir.join(name))
            .find(|path| path.is_file());
        let Some(source) = source else {
            let searched = runtime_dirs
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            panic!(
                "PARAKIT_BUNDLE_CUDA_DLLS=1 could not find CUDA runtime DLL {name} under {searched}"
            );
        };
        let dest = bin_dir.join(name);
        copy_file_or_panic(&source, &dest, "CUDA runtime DLL");
    }
}

fn copy_file_or_panic(source: &Path, dest: &Path, description: &str) {
    std::fs::copy(source, dest).unwrap_or_else(|err| {
        panic!(
            "failed to copy {description} {} to {}: {err}",
            source.display(),
            dest.display()
        )
    });
}

fn write_windows_runtime_manifest(
    bin_dir: &Path,
    accelerators: &AcceleratorConfig,
    cuda: Option<CudaManifest>,
    vulkan: Option<VulkanManifest>,
) {
    let mut required_files = vec!["parakit.exe".to_string()];
    if cfg!(feature = "quantizer") {
        required_files.push("crispasr-quantize.exe".to_string());
    }
    required_files.extend(dll_names(bin_dir, |name| {
        !name.to_ascii_lowercase().starts_with("ggml-cpu-")
    }));

    let accelerator = if accelerators.cuda_enabled {
        Accelerator::Cuda
    } else if accelerators.vulkan_enabled {
        Accelerator::Vulkan
    } else {
        Accelerator::Cpu
    };
    let manifest = RuntimeManifest {
        required_files,
        accelerator,
        cuda,
        vulkan,
    };
    let path = bin_dir.join(RUNTIME_MANIFEST);
    std::fs::write(&path, manifest.to_json()).unwrap_or_else(|err| {
        panic!(
            "failed to write Windows runtime manifest {}: {err}",
            path.display()
        )
    });
}
