# Maintainer Workflows

## Model Artifacts

Upload GGUFs at the root of the preset's Hugging Face model repository under their [preset artifact names](../running.md#model-presets). Keep F16 source GGUFs, including `parakeet-tdt-0.6b-v3-F16.gguf`, for future re-quantization. Follow the [model comparison procedure](quality.md#recommended-ab-procedure) before publishing.

The Parakeet converter, loader, and `crispasr-quantize` path are built around F16/F32 tensors. Treat BF16 as future work until it has explicit support and validation.

## Source Rebuild

Install the [quantizer](../build.md#install-the-q6_k-quantizer). A source rebuild also searches `PATH` for `python3` or `python`, the converter for the selected model, and `download_asr_checkpoint.py` when downloading Qwen or Moondream checkpoints. Parakit passes the scripts to Python, so they need only be readable.

Copy the Python scripts into a directory on `PATH`.

```bash
tool_prefix="$HOME/.local"
mkdir -p "$tool_prefix/bin"
cp vendor/CrispASR/models/convert-parakeet-to-gguf.py \
  vendor/CrispASR/models/convert-qwen3-asr-to-gguf.py \
  scripts/download_asr_checkpoint.py "$tool_prefix/bin/"
export PATH="$tool_prefix/bin:$PATH"
```

On Windows, copy the same three scripts into a directory on `PATH`.

Install the conversion dependencies in the Python environment used by `fetch`.

```bash
python -m pip install -r scripts/requirements-convert.txt
```

Run the [source rebuild commands](../running.md#source-rebuild) for the selected preset.

The v3 path downloads [NVIDIA's official `.nemo`](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) into the model cache root. It converts the checkpoint with `convert-parakeet-to-gguf.py`. The other supported presets use Hugging Face snapshots.

| Preset | Original checkpoint |
| --- | --- |
| `qwen3-asr-0.6b` | [Qwen/Qwen3-ASR-0.6B](https://huggingface.co/Qwen/Qwen3-ASR-0.6B) |
| `qwen3-asr-1.7b` | [Qwen/Qwen3-ASR-1.7B](https://huggingface.co/Qwen/Qwen3-ASR-1.7B) |
| `parakeet-ultra` | [moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra) |
| `parakeet-redux` | [moondream/parakeet-redux](https://huggingface.co/moondream/parakeet-redux) |

Redux conversion reconstructs its packed ternary weights into F16 before Q8_0 quantization. See the [Redux limitations](../running.md#model-presets) and [conversion acceptance checks](quality.md#checkpoint-conversion-acceptance).

Missing tools report their filename and installation guidance before starting conversion.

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
- Benchmark Windows CPU builds with and without OpenBLAS across thread counts on the pinned voice memo. Control OpenMP ownership.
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

Check the PCM input contract, segment text, runtime defaults, and model preprocessing against the new pin. [Native model validation](model-validation.md)
