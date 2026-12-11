# Maintainer Workflows

## Model Artifacts

Upload GGUFs at the root of the preset's Hugging Face model repository under their [preset artifact names](../running.md#model-presets). Keep F16 source GGUFs, including `parakeet-tdt-0.6b-v3-F16.gguf`, for future re-quantization. Follow the [model comparison procedure](quality.md#recommended-ab-procedure) before publishing.

The Parakeet converter, loader, and `crispasr-quantize` path are built around F16/F32 tensors. Treat BF16 as future work until it has explicit support and validation.

## Source Rebuild

Install the [quantizer](../build.md#install-the-q6_k-quantizer) and the converter for the selected model. Downloading a Qwen, Moondream or Cohere snapshot also requires [download_asr_checkpoint.py](../../scripts/download_asr_checkpoint.py). Parakit passes these scripts to Python, so they need only be readable.

From a checkout with submodules initialized, put the scripts on `PATH`.

```bash
tool_prefix="$HOME/.local"
mkdir -p "$tool_prefix/bin"
cp vendor/CrispASR/models/convert-parakeet-to-gguf.py \
  vendor/CrispASR/models/convert-qwen3-asr-to-gguf.py \
  vendor/CrispASR/models/convert-cohere-asr-v2-to-gguf.py \
  scripts/download_asr_checkpoint.py "$tool_prefix/bin/"
export PATH="$tool_prefix/bin:$PATH"
```

On Windows, copy the same scripts into a directory on `PATH`.

Use Python 3.10 or later for the snapshot downloader. `fetch` tries `python3 --version` first and falls back to `python --version` only if that fails. Install the [conversion dependencies](../../scripts/requirements-convert.txt) with the selected interpreter. Substitute `python` below if it was selected.

```bash
python3 -m pip install -r scripts/requirements-convert.txt
```

Run the [source rebuild commands](../running.md#source-rebuild) for the selected preset.

The v3 path downloads [NVIDIA's official `.nemo`](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) into the model cache root. It converts the checkpoint with `convert-parakeet-to-gguf.py`. The other source builds use Hugging Face snapshots at the [revisions pinned for each preset](../../src/models/preset.rs).

| Preset | Original checkpoint |
| --- | --- |
| `qwen3-asr-0.6b` | [Qwen/Qwen3-ASR-0.6B](https://huggingface.co/Qwen/Qwen3-ASR-0.6B) |
| `qwen3-asr-1.7b` | [Qwen/Qwen3-ASR-1.7B](https://huggingface.co/Qwen/Qwen3-ASR-1.7B) |
| `parakeet-ultra` | [moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra) |
| `parakeet-redux` | [moondream/parakeet-redux](https://huggingface.co/moondream/parakeet-redux) |
| `cohere-transcribe-2-nano` | [CohereLabs/cohere-transcribe-2.0-nano](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano) |
| `cohere-transcribe-2` | [CohereLabs/cohere-transcribe-2.0](https://huggingface.co/CohereLabs/cohere-transcribe-2.0) |

Redux conversion reconstructs its packed ternary weights into F16 before Q8_0 quantization. See the [Redux limitations](../running.md#model-presets) and [conversion acceptance checks](quality.md#checkpoint-conversion-acceptance).

For both Cohere presets, check [alignment-head compatibility](architecture.md#model-preparation) when updating the converter.

## Deferred Runtime Work

- Support configurable [push-to-talk shortcuts](../running.md#first-run), including right Command alone or with right Option on macOS. Keep direct platform handling. The macOS event tap should suppress only the selected chord and recover from disabled taps. Preserve [Linux session support](../linux-desktop.md) with an opt-in evdev/uinput proxy and Windows conflict reporting through `RegisterHotKey`.
- Detect [Linux input-source shortcut conflicts](../linux-desktop.md#shortcut-conflicts) automatically.
- Compare idle CPU and first-syllable capture with 350 ms of warm pre-roll versus pause/resume on Linux and macOS.
- Replace fallback microphone polling with Windows `IMMNotificationClient`, PipeWire/PulseAudio registry events and macOS `AudioObject` property listeners. Expose stream state, callback drops and recovery counts in daemon status.
- Evaluate a recording cue confirmed by the first input callback and a short post-roll on release.
- Upgrade `enigo` from 0.2 and validate direct typing across platforms. Retest native paste separately if a desktop regression points to the fallback path.
- Review whether packaged releases should keep [models](../running.md#model-cache) in app data to avoid cache eviction.
- Add an X11 inter-key delay only if a target application misses the XTest paste chord. The smoke test covers event delivery.
- Benchmark MSVC `/GL` and `/LTCG` against `/O2` for transcription speed, build time and packaging impact.
- Verify transitive DLL dependencies in the Windows CPU bundle with a PE dependency walker.
- Benchmark Windows CPU builds with and without OpenBLAS across thread counts on the pinned voice memo. Control OpenMP ownership. Also settle whether the thread variables `Engine::open_with_options` sets on Windows reach their runtimes: (1) whether OpenBLAS honors the open-time `OPENBLAS_NUM_THREADS=1`, by comparing the process thread count after one transcription with the variable unset, `=1` in the shell, and `=16` in the shell (the vendored source predicts it does not on the ggml BLAS backend: `ggml_backend_blas_apply_n_threads` in `ggml/src/ggml-blas/ggml-blas.cpp` calls `openblas_set_num_threads` with the session thread count before every BLAS call, which replaces the environment value, so expect the three runs to match); (2) whether the OpenMP runtime honors `OMP_WAIT_POLICY`, by comparing CPU use in the seconds after a dictation finishes under `ACTIVE`, `PASSIVE` and unset; (3) whether `OMP_NUM_THREADS` changes the OpenMP pool size or transcription time; (4) whether the C-runtime mirror reaches CrispASR, by checking that a Qwen dictation on the context chord reports nonzero context characters in verbose output.
- Complete [native model and physical desktop checks](model-validation.md), including Linux and Windows transports and input backends.

## Updating CrispASR

Update the native source, its nested submodules, both local binding manifests, and `Cargo.lock` together. Keep the binding package versions aligned with upstream. Review changes to the session ABI, model setters, ggml device registry, loader, and platform-specific linkage before changing the pin.

```bash
git submodule update --init --recursive
cd vendor/CrispASR
git fetch --tags
git checkout '<tag-or-commit>'
git submodule update --init --recursive
cd ../..
cargo check
git add vendor/CrispASR native/crispasr/Cargo.toml native/crispasr-sys/Cargo.toml Cargo.lock
cargo check --locked
```

The first `cargo check` refreshes `Cargo.lock` and the locked check verifies it. Review the generated-source corrections for the [inference runtime](../../build/native_correctness.rs) and [quantizer writer](../../build/quantizer.rs) against the new source. Keep each correction until upstream provides equivalent behavior. Build the native library under the [ABI and header requirements](../build.md#crispasr-and-backends) and run the [Rust validation loop](quality.md#rust-validation-loop).

Run the [native model checks](model-validation.md) against the new pin to verify PCM input, segment text, runtime defaults and model preprocessing.
