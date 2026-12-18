# Build

Install Rust 1.87 or newer with [rustup](https://rustup.rs).

## Native Dependencies

Bundled builds require CMake 3.19 or newer and the packages for your platform.

| OS | Packages |
| --- | --- |
| Ubuntu 24.04 | `cmake build-essential libasound2-dev libibus-1.0-dev libxtst-dev libxi-dev libx11-dev libxkbcommon-dev libevdev-dev libxdo-dev libgomp1 pkg-config` |
| Fedora | `cmake gcc-c++ alsa-lib-devel ibus-devel libXtst-devel libXi-devel libX11-devel libxkbcommon-devel libevdev-devel libxdo-devel pkgconf-pkg-config` |
| Arch | `cmake base-devel alsa-lib ibus libxtst libxi libx11 libxkbcommon libevdev xdotool pkgconf` |
| Windows | See the [Windows backend requirements](../scripts/windows/README.md#backend-requirements). |
| macOS | Apple Silicon with Xcode command line tools plus `cmake pkg-config`. Install `libomp` if you want OpenMP support. |

CUDA builds need the CUDA Toolkit with `nvcc` on `PATH`.

For Vulkan on Ubuntu/Debian, install the SDK, shader tools, and driver packages. `spirv-headers` supplies `spirv/unified1/spirv.hpp`.

```bash
sudo apt install libvulkan-dev vulkan-tools glslc spirv-tools spirv-headers mesa-vulkan-drivers
```

## Install

After installing the native dependencies, follow the [Cargo install commands](../README.md#install) on Linux or macOS. Build from a native arm64 terminal on macOS with target `aarch64-apple-darwin`. Rosetta can hide the Metal backend from ggml.

If you already have a checkout, initialize its submodules before running the local install command. GitHub's generated source archives omit `vendor/CrispASR`.

```bash
git submodule update --init --recursive
```

Cargo installs the release build to its bin directory, usually `~/.cargo/bin`. Default Linux builds install both `parakit` and `parakit-ibus` and require the IBus development package even when you use X11. See [IBus setup and upgrades](linux-desktop.md#ibus-setup).

For an X11-only build, select the daemon and bundled runtime features explicitly. You can also enable CUDA or Vulkan. This build has no IBus support, so it cannot do native GNOME Wayland dictation.

```bash
cargo install --locked --path . --no-default-features --features bundled,daemon
```

When relocating a Cargo install, move its `bin` directory and check the destination's [runtime library requirements](#runtime-library-paths). On Windows, [install a bundle](../scripts/windows/README.md#install-an-existing-bundle).

### Install the Q6_K quantizer

Install `crispasr-quantize` for [local Q6_K preparation](running.md#model-presets) or [rebuilding from source](dev/README.md#source-rebuild).

Parakit tries the helper beside its executable first. If it cannot launch that copy, it tries matching files on `PATH` in order. Once a helper starts, Parakit reports its exit result without trying another copy.

#### macOS and Linux

On macOS and Linux, add `--features quantizer` to install `crispasr-quantize` alongside Parakit. Combine it with your accelerator feature if needed. For Metal, use `--features metal,quantizer`.

```bash
cargo install --locked --git https://github.com/pszemraj/parakit.git parakit --features quantizer
# From a checkout with submodules initialized:
cargo install --locked --path . --features quantizer
```

To add or update just the quantizer in an existing install, select its binary and use the same `--root` if you set one. Cargo keeps the helper when you upgrade the daemon alone.

```bash
cargo install --locked --git https://github.com/pszemraj/parakit.git parakit --no-default-features --features quantizer --bin crispasr-quantize
# From a checkout:
cargo install --locked --path . --no-default-features --features quantizer --bin crispasr-quantize
```

#### Windows

Follow the [Windows quantizer install commands](../scripts/windows/README.md#install-the-q6_k-quantizer).

## Isolated Development Builds

Use a separate Cargo target directory when validating changes alongside an installed daemon. Invoke the test binaries by path.

```bash
export CARGO_TARGET_DIR="$PWD/target/tmp/validation/cargo"
cargo build --locked --bin parakit --example transcribe-file
"$CARGO_TARGET_DIR/debug/parakit" --version
```

For Linux IBus validation, also build the helper in the same directory.

```bash
cargo build --locked --bin parakit-ibus
```

Keep accelerator builds in a separate target directory. This Linux example for an RTX 5090 requires a CUDA Toolkit that supports architecture 120.

```bash
export CARGO_TARGET_DIR="$PWD/target/tmp/validation/cargo-gpu"
export PARAKIT_CUDA_ARCHS=120-real
cargo build --locked --features cuda,vulkan --bin parakit --bin parakit-ibus --example transcribe-file
```

Set the architecture for your GPU. Reuse the profile, features, and native settings within each target directory to avoid recompiling C and C++. Follow [Linux GPU validation](dev/quality.md#linux-cudavulkan) to isolate runtime state.

## CPU Builds

The bundled build enables ggml native CPU code, OpenMP when available, and CPU repacking. With GCC or Clang on Linux, `-march=native` specializes code for the build machine's CPU. Check the flags before moving a binary to a different machine.

```bash
parakit doctor --verbose
```

Benchmark different thread counts with the daemon-free [WAV quality target](dev/quality.md#wav-quality-target).

## BLAS And MKL

`PARAKIT_BLAS` selects a build-time CPU matrix library. Values are trimmed and case-insensitive.

```bash
PARAKIT_BLAS=mkl cargo install --locked --path .
PARAKIT_BLAS=generic cargo install --locked --path .
```

Supported values:

| Value | Behavior |
| --- | --- |
| unset, `auto` | macOS uses Accelerate. Windows checks OpenBLAS prefixes. Linux checks configured OpenBLAS prefixes, then pkg-config for MKL and OpenBLAS, then conventional OpenBLAS prefixes. Linux and Windows use native ggml kernels if no compatible library is found. |
| empty, `off`, `none`, `no`, `false`, `0` | Native/OpenMP CPU kernels without BLAS. |
| `openblas` | `GGML_BLAS=ON`, `GGML_BLAS_VENDOR=OpenBLAS`. |
| `mkl`, `intel`, `intel-mkl` | Selects Intel MKL (`Intel10_64lp`) for ggml and requests MKL for the legacy Cohere v1 backend. |
| `generic`, `system`, `blas`, `on`, `yes`, `true`, `1` | `GGML_BLAS=ON`, `GGML_BLAS_VENDOR=Generic`. |
| `accelerate`, `apple` | Apple Accelerate. Apple targets only. |

The provider selection applies to ggml. When BLAS is enabled, CrispASR discovers libraries for its shared mel and CPU kernels separately. For example, with `PARAKIT_BLAS=generic`, ggml can use the system BLAS while those kernels use OpenBLAS. Setting `PARAKIT_BLAS=off` disables all three paths, including on reconfigure. The legacy Cohere v1 backend can still link OpenBLAS. See the [Windows OpenBLAS layout and bundling rules](../scripts/windows/README.md#blas).

Choose OpenBLAS on Ubuntu/Debian with the development package installed.

```bash
sudo apt install libopenblas-dev
PARAKIT_BLAS=openblas cargo install --locked --path .
```

Set `PARAKIT_OPENBLAS_ROOT` to point at a custom OpenBLAS prefix. Linux and Windows also check `OPENBLAS_ROOT`, `OpenBLAS_ROOT`, `OPENBLAS_HOME`, `CMAKE_PREFIX_PATH`, `CONDA_PREFIX`, and vcpkg prefixes. Linux checks `HOMEBREW_PREFIX` and standard system prefixes. See [the list of conventional prefixes](../build/openblas_roots.rs).

To supply OpenBLAS paths manually, set `PARAKIT_BLAS=openblas` along with `BLAS_INCLUDE_DIRS` and `BLAS_LIBRARIES`. In `auto` mode, the build selects a provider before applying these paths. If discovery finds no provider, BLAS stays off.

When `PARAKIT_BLAS` is set, Cargo reports the requested and selected modes. The `cpu:` line in `parakit doctor --verbose` reports the selected mode.

## CrispASR And Backends

Parakit's [build script](../build.rs) obtains archives and runtime dependencies from CMake's File API. The [CrispASR submodule](../vendor/CrispASR) is pinned to v0.8.58.

The [native build hook](../build/native_correctness.cmake) substitutes patched session and backend sources generated under Cargo's `OUT_DIR`. The patches discard partial transcripts on chunk failure, require Qwen and Cohere Transcribe 2 to reach the end-of-sequence token for every transcribed chunk, restrict language-metadata parsing to the output header, and change [how Qwen filters quiet chunks](models/qwen3-asr.md#long-audio-and-inference). Parakeet suppresses successful gap recovery messages but still reports warnings such as a fallback to streamed encoding.

Cohere applies the requested CPU thread count to mel processing, encoding, and decoding, including automatic CPU fallback. The optional encoder BLAS backend is used only with providers that can enforce the limit. With an unidentified BLAS provider or Apple Accelerate, the encoder uses ggml CPU kernels instead.

The pinned CrispASR loader handles UTF-8 Windows paths for both memory-mapped and streamed GGUF weights.

`CRISPASR_LIB_DIR` selects prebuilt shared libraries and skips the bundled source patches. Match the pinned C ABI, including `crispasr_session_open_with_params`, `crispasr_session_set_transcript_mode`, and `crispasr_session_set_word_timestamps`. With `bundled` enabled, supply matching ggml headers and shared libraries exporting the device registry used by `doctor` and GPU preflight.

To use an installed CrispASR library without the device registry adapter, build with `--no-default-features --features daemon`. On Linux, add `ibus` if you need the IBus helper.

For Qwen, the external library also needs the language and token setters, equivalent correctness fixes, and free-form context routing through `CRISPASR_QWEN3_HOTWORDS_AS_CONTEXT=1`. For Cohere, the external library must also enforce per-chunk completion and apply the thread budget to the frontend and CPU inference.

`CRISPASR_SRC_DIR` selects the native tree, including the ggml headers for the device registry adapter. The directory must contain `CMakeLists.txt`. A bundled build also requires the pinned ABI and the source anchors used by the corrections. The [Rust bindings](../native) always come from the submodule.

The [optional quantizer](../build/quantizer.rs) uses the pinned submodule even when the daemon builds against a different source tree or library. Its separate GGML archive uses CrispASR's tensor-name limit. The build compiles a generated copy of the upstream writer that reports incomplete GGUF writes as errors.

For CUDA builds, set `PARAKIT_CUDA_ARCHS` to override ggml's native architecture selection. The build passes a nonblank value to `CMAKE_CUDA_ARCHITECTURES`. Use a value such as `89-real` or join multiple architectures with semicolons.

On every platform, the build sets `GGML_CCACHE=OFF` for the native library and the quantizer's GGML archive, so ggml does not add a second cache launcher when ccache is installed. Compiler caching stays with the selected compiler or wrapper.

Cargo features set the corresponding CMake options.

| Cargo feature | CMake option |
| --- | --- |
| `cuda` | `GGML_CUDA=ON`, `GGML_CUDA_NCCL=OFF` |
| `vulkan` | `GGML_VULKAN=ON` |
| `metal` | `GGML_METAL=ON`, `GGML_METAL_EMBED_LIBRARY=ON` |

Metal builds embed shader source in the binary and compile it at runtime on first GPU use. On non-Apple targets, multi-backend builds with CUDA or Vulkan ignore Metal with a warning. See [all-features validation](dev/quality.md#gpu-feature-validation) for hosts without every accelerator toolchain.

## Runtime Library Paths

On Linux, inspect the installed executable's shared dependencies and loader paths.

```bash
ldd "$(command -v parakit)"
readelf -d "$(command -v parakit)" | grep -E "NEEDED|RPATH|RUNPATH"
```

On macOS, use `otool`.

```bash
otool -L "$(command -v parakit)"
otool -l "$(command -v parakit)" | grep -A2 LC_RPATH
```

For a bundled build, expect system libraries, Apple frameworks on macOS, and selected external runtimes. CrispASR/ggml shared libraries and paths into the checkout or Cargo output indicate an unexpected dependency. Builds using `CRISPASR_LIB_DIR` retain the external-library search path.
