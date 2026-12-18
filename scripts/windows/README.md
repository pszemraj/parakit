# Windows Build Scripts

## Backend Selection

Run from the repository root on native Windows. Choose one backend and install its [prerequisites](#backend-requirements).

```bat
scripts\windows\build.bat --backend cpu
scripts\windows\build.bat --backend vulkan
scripts\windows\build.bat --backend cuda
```

Without `--backend`, the menu accepts Up/Down, `1`/`2`/`3`, and Enter. CPU is selected initially. In PowerShell, use `.\scripts\windows\build.ps1` with the same options.

The script assembles an app bundle in `target\parakit-windows-x86_64-<backend>`. After installing, open a new terminal and follow [first run](../../docs/running.md#first-run).

## Build Options

| Option | Behavior |
| --- | --- |
| `--backend cpu\|cuda\|vulkan` | Selects the compute backend. Without this flag, the [interactive selector](#backend-selection) opens. |
| `--cpu` | Alias for `--backend cpu`. |
| `--cuda` | Alias for `--backend cuda`. |
| `--vulkan` | Alias for `--backend vulkan`. |
| `--with-quantizer`, `--quantizer-only` | See [quantizer installation](#install-the-q6_k-quantizer). |
| `--blas auto\|off\|openblas\|mkl\|generic` | Sets `PARAKIT_BLAS` for this build. Omitting the flag uses the inherited value or autodetects when it is unset. |
| `--openblas-root DIR` | Sets `PARAKIT_OPENBLAS_ROOT` when `--blas` is omitted or is `auto` or `openblas`. See the [OpenBLAS layout](#blas). |
| `--bundle-cuda-dlls` | For CUDA builds, copies `cudart64_*.dll`, `cublas64_*.dll`, and `cublasLt64_*.dll` into the bundle. |
| `-Profile release\|debug`, `--release` | Selects the Cargo profile. The default is `release`. Use `-Profile debug` in PowerShell, which can consume the legacy `--debug` shorthand. |
| `--no-submodules` | Skip [automatic submodule setup](#build-process). Requires a populated `vendor\CrispASR` checkout. |
| `--no-install` | Builds the repo-local bundle without installing it. Install-only options have no effect. |
| `--no-user-path` | Skip adding the install directory to User `PATH`. |
| `--install-dir DIR` | Set the install directory. Default `%LOCALAPPDATA%\Programs\parakit`. |
| `-h`, `--help` | Prints help. |

## Install the Q6_K quantizer

Add `--with-quantizer` to bundle and install `crispasr-quantize.exe` alongside the daemon.

```bat
scripts\windows\build.bat --backend cpu --with-quantizer
```

Use `--quantizer-only` to add the helper to an existing [install directory](#build-options).

```bat
scripts\windows\build.bat --quantizer-only
```

The add-on leaves `parakit.exe`, its runtime DLLs, and User `PATH` in place. It uses the base Windows build toolchain for any installed backend. With `--no-install`, the script prints the built executable's path. After installing, retry the [Q6_K preparation](../../docs/running.md#model-presets) that needed the helper.

[App-directory lookup](../../docs/build.md#install-the-q6_k-quantizer) requires Parakit 0.5.6 or newer. With an older version, put the app directory on `PATH` in the shell where you run Parakit, even if you invoke `parakit.exe` by its full path.

A full reinstall or backend switch keeps the installed quantizer. Include `--with-quantizer` on a later build to update it with the pinned CrispASR version.

## BLAS

Use the OpenBLAS directory that contains `include\`, `bin\`, and `lib\` as the prefix. It needs `cblas.h` under `include\` or `include\openblas\`, a runtime DLL under `bin\`, and an import library under `lib\` (`.lib` for MSVC or `.dll.a` for GNU). See the [BLAS search order](../../docs/build.md#blas-and-mkl).

Set the prefix explicitly when OpenBLAS is installed in a custom directory.

```bat
scripts\windows\build.bat --backend cpu --blas openblas --openblas-root "C:\path\to\OpenBLAS"
```

The bundle includes the detected OpenBLAS DLL and adjacent runtime DLLs such as OpenMP, gfortran, GCC, quadmath, and winpthreads. Setting both `BLAS_INCLUDE_DIRS` and `BLAS_LIBRARIES` skips OpenBLAS DLL bundling. Make those runtime DLLs available beside the installed app or on `PATH`.

## Backend Requirements

Use the x86-64 MSVC [Rust toolchain](../../docs/build.md) and Visual Studio 2022 with the "Desktop development with C++" workload. Put [CMake](../../docs/build.md#native-dependencies) on `PATH`. GPU builds also need Ninja, which can come from Visual Studio's CMake tools.

| Backend | Build requirements | Runtime requirements |
| --- | --- | --- |
| CPU | Base toolchain | Any selected [BLAS runtime](#blas) |
| CUDA | NVIDIA CUDA 12.x or 13.x Toolkit with `nvcc`. The script can infer `CUDA_PATH` from `nvcc.exe` on `PATH`. | A compatible NVIDIA display driver and the CUDA runtime and cuBLAS DLLs in the app directory or on `PATH`. The CUDA 13.x toolkit requires a separate display-driver install. |
| Vulkan | LunarG Vulkan SDK with `glslc`. The script uses `VULKAN_SDK` if set. Otherwise it looks for the SDK containing `glslc.exe` on `PATH`, then checks `C:\VulkanSDK\*`. | A compatible NVIDIA, AMD, or Intel driver with `vulkan-1.dll` in System32 or on `PATH`. |

Use `--bundle-cuda-dlls` when the destination lacks the CUDA runtime DLLs. The `cublasLt64_*.dll` copy can substantially enlarge the bundle. When supplying DLLs separately, put them beside the app or on `PATH`. Setting `CUDA_PATH` alone does not add its `bin` directory to the Windows loader search path.

For CUDA architecture selection, see [`PARAKIT_CUDA_ARCHS`](../../docs/build.md#crispasr-and-backends). For model conversion tools, see [source rebuild](../../docs/dev/README.md#source-rebuild).

GPU builds select Ninja and reuse or activate an amd64 Visual Studio developer environment before Cargo runs. Ninja selects the toolkit through `nvcc` and `CUDA_PATH`. If a direct Cargo build reports an empty CUDA Toolkit directory from MSBuild, use the [bundle script](#backend-selection).

Build directories are separate by backend under `CARGO_TARGET_DIR` or the repository's `target`. For a deep checkout, the Vulkan build falls back to `$env:USERPROFILE\parakit-target\vulkan` to keep shader generator paths short. A custom `CARGO_TARGET_DIR` that exceeds the limit fails before CMake starts.

Use a short base path if you need to set it explicitly.

```powershell
$env:CARGO_TARGET_DIR = "$env:USERPROFILE\parakit-target"
.\scripts\windows\build.ps1 --backend vulkan --no-install
```

If the shader generator reports `linking multiple files is not supported yet`, capture the exact `glslc` command to diagnose the SDK or ggml.

## Build Process

`build.ps1` invokes `cargo build --locked` with the selected profile and accelerator feature. It clears `CRISPASR_LIB_DIR` during the build so the app links the bundled runtime.

After a successful or failed build, the script restores the caller's settings for `CRISPASR_LIB_DIR`, `CMAKE_GENERATOR`, `PARAKIT_BLAS`, `PARAKIT_OPENBLAS_ROOT` and `PARAKIT_BUNDLE_CUDA_DLLS`. If the build overrides an empty `PARAKIT_BLAS`, Windows PowerShell 5.1 restores the equivalent [`off` setting](../../docs/build.md#blas-and-mkl).

The app directory contains the [manifest and runtime files](#runtime-manifest), `LICENSE`, and `README.md`. Each build replaces the bundle directory for that backend, even when you switch Cargo profiles. Copy any bundle you want to keep before rebuilding.

The script uses the populated CrispASR checkout as-is, including a different local revision. Otherwise it initializes the submodule non-interactively. On a firewalled machine, start with a checkout or archive containing `vendor\CrispASR` and use `--no-submodules` to skip the Git attempt.

## Install An Existing Bundle

Keep the full bundle together when copying it to another machine. Stop a running daemon with `parakit stop`, then run the installer from a checkout containing the scripts.

```powershell
.\scripts\windows\install.ps1 -BundleDir .\target\parakit-windows-x86_64-cpu -InstallDir "$env:LOCALAPPDATA\Programs\parakit"
```

Pass the copied bundle's path to `-BundleDir`. Check the destination's [runtime dependencies](#backend-requirements). Both install commands resolve relative destinations from the calling shell. Use `-NoUserPath` with `install.ps1` to skip the User `PATH` update.

To add just the quantizer from a copied bundle built with `--with-quantizer`, use `-QuantizerOnly` with the existing app directory. This runs the installer on the destination without a build toolchain.

```powershell
.\scripts\windows\install.ps1 -BundleDir .\target\parakit-windows-x86_64-cpu -InstallDir "$env:LOCALAPPDATA\Programs\parakit" -QuantizerOnly
```

Install as your desktop user in a per-user directory. Installing needs no administrator rights or Developer Mode and leaves the system `PATH` unchanged. The installer refuses system paths and non-empty custom destinations without a `.parakit-install` marker. Reinstalling replaces the entire app directory so old accelerator DLLs are removed.

## Runtime Manifest

Cargo writes `parakit-runtime-manifest.json` and bundled DLLs under `OUT_DIR/bin`. The bundle script locates the output via Cargo's JSON build messages and copies the executable and runtime files listed in `required_files`. The manifest identifies the accelerator and external DLLs expected on the destination.

`install.ps1` checks the runtime manifest and verifies that the external DLLs are available. It runs `parakit --version` in a staging directory and again at the installed path. If the replacement fails, it restores the previous directory or reports the backup path if restoration fails. A `0xC0000135` result reports a missing DLL before any `PATH` update.

For loader errors, check the [backend requirements](#backend-requirements). Once the binary launches, inspect [compute devices](../../docs/running.md#device-selection) and run the [Windows deep insertion check](../../docs/windows-desktop.md#doctor---deep).

If Group Policy blocks User `PATH` writes, the installed app remains usable. Run `parakit.exe` directly from the app directory or add it through your endpoint-management tool.

For TLS interception and proxy setup, see [download troubleshooting](../../docs/troubleshooting.md#downloads-behind-a-corporate-proxy).
