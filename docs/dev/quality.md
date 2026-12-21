# Validation

Use real speech recordings to assess transcription quality and synthetic fixtures to isolate signal-processing behavior.

## Rust Validation Loop

Run the full loop in order before committing Rust or runtime changes:

```bash
cargo fmt --package parakit
rustdoc-checker . --exclude target,vendor,.claude,local-scratch --strict
cargo check --workspace --all-targets
cargo test
cargo clippy --workspace --all-targets -- -D warnings
cargo build
cargo check --workspace --all-targets --all-features
```

The all-features check can request accelerator toolchains that the current host does not have. Follow [GPU Feature Validation](#gpu-feature-validation) for the host-specific fallback, then run the native GPU build and runtime checks on each supported platform.

For changes to the quantizer, run `cargo test --all-targets --features quantizer` with the daemon's bundled inference library enabled. This covers explicit selection of the quantizer binary in the test harness. On Linux it also tests that an output write failure returns an error, using a GGUF with a long tensor name.

Run `cargo test --lib preset_artifacts_and_source_revisions_exist_on_hub -- --ignored` when changing preset metadata. This opt-in network test checks every hosted Q8_0 and Q6_K filename, the hosted F16 filename each locally quantized Q6_K starts from, and each pinned Hugging Face checkpoint revision without downloading model weights.

`tests/native_correctness_build.rs` verifies bundled source-patch application, the CMake hook that compiles the generated copies, and model-free native decoder fault and correctness checks. Readiness option restoration on success and failure is covered by the Rust inference tests. The opt-in loaded-Qwen test checks that readiness restores a one-token budget, incomplete decodes return errors, and the same session recovers with a sufficient budget and repeats its complete transcript. Point `PARAKIT_LIVE_MODEL` at a Qwen GGUF inside the checkout and run:

```sh
cargo test --lib inference::engine::tests::loaded_qwen_restores_budget_and_recovers_after_incomplete_decode -- --ignored --exact --test-threads=1
```

The opt-in loaded-Cohere test transcribes a short clip and a two-chunk clip. It repeats both with a temporary model copy limited to six tokens after the prompt, then to zero. It checks the native diagnostics to distinguish reaching the generation limit without an end-of-sequence token from having no room to decode. Point `PARAKIT_LIVE_COHERE_MODEL` at a Cohere Transcribe 2 GGUF inside the checkout and run:

```sh
cargo test --lib inference::engine::tests::loaded_cohere_discards_chunks_that_end_without_eos -- --ignored --exact --nocapture
```

The native opt-in test builds a separate CPU library using the production source corrections and CMake hook. Only that generated source copy calls the test fault wrappers. It injects decoder embedding and forward-pass failures, invalid EOS tokenizations, and a second-chunk embedding failure after a completed first chunk. Each failure must return no C API result, and the same loaded session must recover without changing its complete transcript. With the same repo-local `PARAKIT_LIVE_MODEL`, run:

```sh
cargo test --test native_correctness_build loaded_qwen_session_faults_discard_partial_text_and_recover -- --ignored --exact --nocapture
```

These opt-in CPU checks complement the [Qwen comparisons](#qwen-and-moondream-comparisons) and [native acceptance cases](model-validation.md#qwen-options-long-input-and-reload), which cover recognition quality and the supported devices.

## GPU Feature Validation

Use the [Windows scripts](../../scripts/windows/README.md) for native CUDA/Vulkan builds. Raw `cargo check --workspace --all-targets --all-features` may still enter CMake's Visual Studio generator and fail before Rust typechecking if Visual Studio CUDA BuildCustomizations are stale. A known failure leaves `CudaToolkitDir` empty and reports `CUDA Toolkit directory '' does not exist`.

When that happens, record the exact CUDA/MSBuild error, then validate the Rust all-features surface with an existing bundled archive directory:

```powershell
$env:CRISPASR_LIB_DIR = (Resolve-Path 'target\debug\build\parakit\<hash>\out\lib').Path
cargo check --workspace --all-targets --all-features
Remove-Item Env:\CRISPASR_LIB_DIR
```

This is a typechecking-only fallback. `CRISPASR_LIB_DIR` requests dynamic linkage, while the bundled directory contains static archives; it cannot be used for `cargo build`, `cargo test`, or a runnable binary. It does not replace the [native Windows build and inference checks](model-validation.md#windows-cpu-and-supported-gpu-backends).

Use the actual output directory from the successful native build, including any custom target directory and profile. The Windows example uses Cargo 1.100's layout; earlier Cargo versions use `build\parakit-<hash>\out\lib`.

On the tested CUDA 13.1/MSVC 14.44 toolset, the SDK's `cuda.lib` driver-loader object requests `LIBCMT` and emits `LNK4098` with `/MD` consumers. The same warning reproduces in a standalone driver-API program. Record this verified SDK warning exception with the validation evidence and complete the native CUDA inference checks.

[CUDA 13 on Windows uses the runtime supplied with the display driver](https://docs.nvidia.com/cuda/cuda-runtime-api/cuda_runtime_api/group__CUDART____VERSION.html), which can report a different minor version from the build toolkit. Preserve native version-mismatch warnings in the evidence; quiet mode still reports warnings.

On macOS, raw `--all-features` also enables CUDA and can fail in CMake before Rust typechecking when the CUDA Toolkit is not installed. Use the same typechecking-only `CRISPASR_LIB_DIR` fallback to validate the Rust all-features surface; validate Metal with the native macOS build and `doctor`.

```bash
CRISPASR_LIB_DIR="$PWD/target/debug/build/parakit/<hash>/out/lib" \
  cargo check --workspace --all-targets --all-features
```

Replace `<hash>` with the directory from the successful native build; do not point the fallback at unrelated or stale archives. Unset `CRISPASR_LIB_DIR` before the next native build or runtime check.

### Linux CUDA/Vulkan

Check `nvidia-smi` for active compute jobs before loading models. Build the daemon and helper in an [isolated target directory](../build.md#isolated-development-builds); do not install the validation binary over the running daemon. The commands below assume `CARGO_TARGET_DIR` still names that GPU build.

```bash
mkdir -p target/tmp/validation
CONFIG_PATH="$PWD/target/tmp/validation/config.toml"
PRESET=qwen3-asr-0.6b
printf '[daemon]\nmodel_preset = "%s"\ndevice = "gpu"\n' "$PRESET" > "$CONFIG_PATH"
export XDG_CACHE_HOME="$PWD/target/tmp/validation/cache"
MODELS_DIR="$XDG_CACHE_HOME/parakit/models"
```

Fetch the selected preset with `"$CARGO_TARGET_DIR/debug/parakit" --models-dir "$MODELS_DIR" fetch --model-preset "$PRESET"` or point `MODELS_DIR` at an existing test cache. The config file gives `doctor` and the daemon the same preset and GPU setting.

On a live Linux desktop, `doctor` can still find the current daemon's lock through [`XDG_RUNTIME_DIR`](../configuration.md#xdg_runtime_dir). Stop the running daemon before checking full readiness. For device visibility alone, read the verbose diagnostics even if the daemon check fails. The worker simulation bypasses the lock.

Check backend visibility before inference.

```bash
CUDA_VISIBLE_DEVICES=0 GGML_VK_VISIBLE_DEVICES= \
  "$CARGO_TARGET_DIR/debug/parakit" --config "$CONFIG_PATH" --models-dir "$MODELS_DIR" doctor --verbose
env -u GGML_VK_VISIBLE_DEVICES CUDA_VISIBLE_DEVICES= \
  "$CARGO_TARGET_DIR/debug/parakit" --config "$CONFIG_PATH" --models-dir "$MODELS_DIR" doctor --verbose
```

The first command exposes CUDA and hides Vulkan; the second hides CUDA and lets Vulkan select a discrete GPU. Check the device name in the native diagnostics. Use `GGML_VK_VISIBLE_DEVICES` to pin a Vulkan device when necessary, as described in [environment variables](../configuration.md#environment-variables). `--device gpu` alone does not distinguish CUDA from Vulkan in a build containing both.

A verbose Vulkan run in a dual-backend build can report `no CUDA-capable device is detected` because CUDA was deliberately hidden. Confirm that the selected device is Vulkan on the intended GPU.

Run the built [WAV helper](#wav-quality-target) and [real worker simulation](#ptt-worker-simulation) directly, preserving the GPU build's feature set:

```bash
CUDA_VISIBLE_DEVICES=0 GGML_VK_VISIBLE_DEVICES= \
  "$CARGO_TARGET_DIR/debug/examples/transcribe-file" \
  --models-dir "$MODELS_DIR" \
  --model-preset "$PRESET" --device gpu --threads 8 \
  --audio local-scratch/juniper-voicememo-DO_NOT_DELETE.wav \
  --warmup --repeat 2
CUDA_VISIBLE_DEVICES=0 GGML_VK_VISIBLE_DEVICES= \
  "$CARGO_TARGET_DIR/debug/parakit" --config "$CONFIG_PATH" --models-dir "$MODELS_DIR" \
  start --verbose --threads 8 --no-cleaning \
  --simulate-ptt-audio local-scratch/juniper-voicememo-DO_NOT_DELETE.wav \
  --model-idle-minutes 1 --simulate-ptt-repeat 2 --simulate-ptt-idle-seconds 63 \
  --log-dir "$PWD/target/tmp/validation/logs"
```

For Vulkan, replace the CUDA environment prefix on both commands with `env -u GGML_VK_VISIBLE_DEVICES CUDA_VISIBLE_DEVICES=` or pin a Vulkan device explicitly. Apply these commands to the matrix and acceptance cases in [native model validation](model-validation.md). The worker's two idle waits take at least 126 seconds per model/backend pair.

Keep raw transcripts and timings with the other [matrix evidence](model-validation.md#shared-test-matrix) under `target/tmp/`.

## Rust Source Coverage

Install Rust's coverage tools once:

```bash
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov --locked
```

Run the workspace tests with source instrumentation and print the Rust coverage summary:

```bash
cargo coverage
```

This alias uses the default features and Cargo test-target surface, including the test-enabled `transcribe-file` example. Use `cargo coverage --all-targets` for the remaining Cargo target kinds, and pass explicit feature flags when measuring feature-gated code.

Generate a browsable per-line report when investigating an untested branch:

```bash
cargo coverage-html
```

The aliases are defined in [`.cargo/config.toml`](../../.cargo/config.toml). By default, `cargo-llvm-cov` keeps instrumented artifacts under `target/llvm-cov-target`, separate from ordinary builds. Reports cover parakit's Rust code, not linked CrispASR C/C++ code. They also cover only code compiled for the current host and feature set, so macOS coverage does not validate Linux or Windows branches. Use coverage to locate test gaps; do not treat a percentage as evidence of transcription quality, desktop integration, or paste safety.

## WAV Quality Target

Run the [WAV helper](../../examples/transcribe_file.rs) without desktop dependencies to get raw transcripts and timings from the daemon's `Engine`.

```bash
cargo run --release --no-default-features --features bundled --example transcribe-file -- \
  --audio clips/example.wav
```

Use `--model /path/to/model.gguf` to compare a specific [local GGUF](../running.md#model-cache). The `device:` line reports the requested mode. Check the [native diagnostics](#gpu-feature-validation) to confirm which device ran inference before comparing timings.

The example ignores the daemon's `config.toml`. It accepts the same [model cache](../running.md#model-cache), [preset and precision](../running.md#model-presets), [source language](../configuration.md#source-language), [Qwen token budget](../models/qwen3-asr.md) and [Cohere transcript mode](../configuration.md#cohere-transcription) flags as `parakit start`.

```bash
cargo run --release --no-default-features --features bundled --example transcribe-file -- \
  --audio clips/example.wav --model-preset qwen3-asr-1.7b \
  --language auto --qwen-max-new-tokens 512
```

For latency work, use short real clips around 2s, 5s, 15s, and 25s. Longer quality clips help catch transcription drift, but should not drive startup or post-release latency policy. Use `transcribe-file --warmup` to apply the [daemon readiness policy](../running.md#idle-model-offload). For Parakeet or Cohere diagnostics, repeat `--warmup-seconds N` to choose synthetic audio lengths. Qwen always needs the speech-based probe when warming up, so use `--warmup` for Qwen.

## PTT Worker Simulation

The Rust suite uses the production recording coordinator and worker with a test audio manager and fake engine. It checks PCM capture across reload, release before and after readiness, history, and session destruction. Use the WAV simulation for real inference and the [desktop checks](model-validation.md#physical-desktop-checks) for physical hotkey and microphone behavior.

Run real inference through the daemon worker with a WAV file and an isolated configuration. For the pinned 55.36-second Juniper voice memo, use the original Parakeet v3 Q8_0 GGUF explicitly. Obtain the WAV and its reference transcript from the validation owner, or substitute a real speech WAV and its own reference.

```bash
mkdir -p target/tmp/ptt-smoke
touch target/tmp/ptt-smoke/config.toml
model=models/parakeet-tdt-0.6b-v3-q8_0.gguf
wav=local-scratch/juniper-voicememo-DO_NOT_DELETE.wav
cargo run -- --config target/tmp/ptt-smoke/config.toml \
  start -m "$model" --device cpu --threads 8 --no-cleaning \
  --simulate-ptt-audio "$wav"
```

Set `model` and `wav` to your local fixture paths. The WAV goes through the shared resampler and worker start/stop events. Compare the raw transcript with the reference using task-appropriate tolerance. For another backend, use its build features and device flag. In PowerShell, create an empty file at the `--config` path and pass the Windows fixture paths.

Simulation bypasses the daemon singleton and control endpoint and leaves an existing daemon running. Avoid concurrent inference when measuring timings.

Add `--model-idle-minutes 1 --simulate-ptt-repeat 2 --simulate-ptt-idle-seconds 61` to test idle reload. Both simulate flags require `--simulate-ptt-audio`. The worker acknowledges every dictation, and simulation verifies residency after each wait, including the final one. The immediate simulated release exercises queuing during reload. With history enabled and context disabled, transcripts must match across cycles on the same worker. Missing transcripts, reload failures, and missed offloads return a failure status. Use `--model-idle-minutes 0` to check that the session remains loaded.

Simulation uses the original shortcut's mode. Enable [Qwen context on that shortcut](../models/qwen3-asr.md#prior-dictation-context) to test context across captures. Keep context disabled for reload-parity checks.

### Cleaned Worker Parity

Use the same executable and `--config` path for worker simulation, `config show`, and `rules test`. Start with defaults, then repeat with the aggressive profile, a custom number threshold, repetition exceptions, disabled numeric passes, and word replacements. The [cleaner unit tests](../../src/rules/tests.rs) and [pipeline regressions](../../tests/cleaning_regressions.rs) cover text-level boundaries.

Run the pinned WAV with `--no-cleaning` to check recognition, then with `--cleaning --log-dir PATH` to check post-processing. Feed that run's exact JSONL `raw` text to `rules test`. Compare `Clean:` with JSONL `cleaned` and check rule names and order. Match the worker's effective cleaning overrides in the preview. [Rule preview options](../cleaning-rules.md#inspect-and-test)

Rerun the simulation with the same configuration and compare config read-back, `ruleset_id`, and `cleaner_version`. On a quiet run with a prepared model, verify empty stdout, record any stderr warnings, and check the JSONL for a cleaned transcript and a skipped insertion with no paste event. [Transcription and insertion fields](../logging.md)

## NeMo Reference Helper

The Python helper runs NVIDIA NeMo's official [Parakeet-TDT-0.6B-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) path:

```bash
python scripts/transcribe_nemo_parakeet.py clips/example.wav
```

Use a separate Python environment. NeMo and PyTorch are heavy dependencies and are not needed for the Rust daemon:

```bash
python -m venv target/tmp/.venv-nemo
source target/tmp/.venv-nemo/bin/activate
python -m pip install --upgrade pip
python -m pip install -r scripts/requirements-nemo.txt
```

For CUDA, install the PyTorch build appropriate for the machine first if the default wheel resolver does not pick the right one. The script has hard imports for PyTorch and NeMo so a broken reference environment fails immediately.

## Recommended A/B Procedure

For NVIDIA v3 validation, select `--model-preset parakeet-v3` and use its matching F16 and Q8_0 artifacts. Parakeet Ultra uses post-trained weights. Follow [Qwen and Moondream comparisons](#qwen-and-moondream-comparisons) for its original-checkpoint reference.

Choose 5 to 10 real clips covering short and long utterances, clean and noisy audio, technical vocabulary and a normal dictation pace. Include at least one hesitation or restart.

Run the same WAV inputs through NVIDIA's official Parakeet-TDT-0.6B-v3 with [NeMo](#nemo-reference-helper), then through Parakit with F16 and cached Q8_0. Compare raw transcripts for omissions, negations, numbers and named entities.

Use NeMo as the model reference and previous Parakit/CrispASR output as a regression baseline. Label human-reviewed transcripts separately. When outputs differ, listen to the recording. For a shorter crop, check the speech at both cut points against that crop.

- Accept punctuation, capitalization, whitespace and isolated cleanup differences that preserve meaning.
- Reject missing words, wrong technical terms, substitutions that repeat across clips and many wrong words in a short utterance.

If F16 differs materially from the reference, inspect CrispASR's Parakeet preprocessor first. If F16 matches but Q8_0 is worse, suspect the hosted artifact or quantizer path.

Parakeet v3 detects the language automatically. Parakit warns and ignores a forced language with this model. Check non-English or code-switched dictation against real clips before relying on it. Accents, noise, proper nouns, and technical vocabulary can change language detection behavior.

### Qwen And Moondream Comparisons

Run the same known-bad recordings through Parakeet v3, Qwen 1.7B F16, and Qwen 1.7B Q8_0, then repeat for 0.6B. Fetch the F16 files into an isolated model cache.

```bash
parakit --models-dir target/tmp/validation/models fetch cstr/qwen3-asr-1.7b-GGUF --file qwen3-asr-1.7b-f16.gguf
parakit --models-dir target/tmp/validation/models fetch cstr/qwen3-asr-0.6b-GGUF --file qwen3-asr-0.6b.gguf
```

Use the resulting printed model paths with `transcribe-file --model`. Compare against the [official Qwen implementation](https://huggingface.co/Qwen/Qwen3-ASR-0.6B#python-package-usage) as a separate reference. Keep forced language and token budget the same across comparisons; automatic detection and forced English are distinct cases. Include short speech, silence, the pinned Juniper recording, and speech spanning a 30-second Qwen chunk boundary. Use raw output (`--no-cleaning` in daemon simulation), then verify repeated inference and idle offload/reload preserve the options and transcript.

The legacy `qwen-asr` 0.0.6 eager/SDPA audio encoder computes window boundaries but does not apply its window mask. CrispASR's dense audio attention matches that path, so agreement between these implementations can reproduce shared attention behavior. Parakit's [attention default and override semantics](../configuration.md#crisp_audio_windowed_attn) differ from that legacy path. [Qwen PR #103](https://github.com/QwenLM/Qwen3-ASR/pull/103) passes the mask to the encoder layers. The native Qwen implementation in Transformers 5.13.0 instead splits eager/SDPA attention into separate audio windows; use the official [`-hf` checkpoints](https://huggingface.co/Qwen/Qwen3-ASR-1.7B-hf) for that reference.

To investigate a consequential disagreement, compare F16 with dense and windowed audio attention using CrispASR's existing environment switch. Disable its repetition repair in both diagnostic arms so the generated output remains observable:

```bash
CRISPASR_NGRAM_LOOPFIX_OFF=1 CRISP_AUDIO_WINDOWED_ATTN=0 \
  "$CARGO_TARGET_DIR/debug/examples/transcribe-file" \
  --model path/to/qwen3-asr-1.7b-f16.gguf --device gpu \
  --audio clips/example-16k.wav --warmup --repeat 2 \
  --language auto --qwen-max-new-tokens 512
CRISPASR_NGRAM_LOOPFIX_OFF=1 CRISP_AUDIO_WINDOWED_ATTN=1 \
  "$CARGO_TARGET_DIR/debug/examples/transcribe-file" \
  --model path/to/qwen3-asr-1.7b-f16.gguf --device gpu \
  --audio clips/example-16k.wav --warmup --repeat 2 \
  --language auto --qwen-max-new-tokens 512
```

Use the same build and backend in both arms. Prepare one mono 16-kHz PCM input and give each implementation the same sample ranges. Native long-input chunks use energy-dependent boundaries below the 30-second limit; transcribing the whole recording in Python changes the decoder context. Record actual native chunk ranges when diagnosing a difference, then feed those exact slices to the reference. Include clips around the audio encoder's 8-second window boundary as well as the long-input chunk boundary.

For preprocessing comparisons, also start from the original recording and capture the output of the production WAV and microphone resamplers. Record decoded sample counts, channel mixing, scaling, filter settings, alignment and flushed tails before comparing that PCM with SciPy or the demo's librosa path. A delay reported by a resampler is not sufficient evidence to trim samples; measure alignment on the resulting waveforms.

Librosa's `soxr_hq` path calls SoXR at HQ quality with energy scaling disabled and fixes the final length to the ceiling of the sample-rate ratio. A native comparison can use SoXR directly with float32 mono input, matching quality and final-length handling; streaming comparisons must also signal end of input and drain the output. Parakit's file and microphone paths instead share a 256-tap Rubato sinc resampler with 256 oversampling, .95 cutoff and linear interpolation. Both drain the final filter tail to the recording's nominal sample count and reset between recordings. This is a separate native resampler, not an exact SoXR implementation, and the attention environment switch does not change it.

Compare float32 mel features on identical PCM before changing the encoder. If generated tokens differ, inspect encoder embeddings and the first differing logits under the same preceding tokens. F16 weights do not imply identical intermediate precision or GPU kernels, and a small numeric difference can change later words after greedy decoding diverges. Keep native F16, native quantized and Python BF16 results separate.

Keep context, system text and hotwords empty. Use batch size one and greedy decoding. Record the reference versions, checkpoint revisions, model dtype and raw tokens through EOS or token exhaustion. Verify the audio encoder's actual attention implementation by inspecting its mask or per-window call shapes.

For web demos, also record the uploaded file's sample rate, decoded PCM and resampling method. Preparing a separate 16 kHz waveform can change recognition.

Score complete transcripts separately from failed decodes and those that exhausted their token budget. Listen for omitted words and changes in meaning such as dropped negations before choosing a default. In both attention modes, compare the same loud passage followed by quiet speech, steady noise or brief clicks. Check the [final chunk](../models/qwen3-asr.md#long-audio-and-inference) for missing speech or invented text. Also test silence and repeated long input.

For [Ultra](https://huggingface.co/moondream/parakeet-ultra) and [Redux](https://huggingface.co/moondream/parakeet-redux), compare the Q8_0 presets with the original checkpoints through CrispASR's existing Hugging Face reference helpers and a short independent Photon run. Photon's packed Redux implementation and VAD segmentation differ from the GGUF runtime; record those conditions rather than attributing their speed or memory figures to parakit.

Record failures, cold/warm latency, and host/GPU memory. Keep downloaded reference weights, dependencies, and generated evidence under ignored scratch directories. Check for active training or other GPU jobs before each hardware run and defer GPU tests while they occupy the device.

### Parakeet CPU Comparison

Use the [WAV quality target](#wav-quality-target) with `--device cpu --repeat 3` and each `--model-preset` on the same recordings. Keep the build profile, native libraries, thread counts, and BLAS settings fixed. Record loading separately from inference, and distinguish the first inference from repeated calls on one loaded engine. Keep each run's timings, [raw-text comparison](#recommended-ab-procedure), and [peak process RSS](memory.md#measuring-memory) under `target/tmp/`.

### Checkpoint Conversion Acceptance

Install the [conversion tools](README.md#source-rebuild). Run the [source rebuild](../running.md#source-rebuild) with an isolated model cache and `--keep-f16 --force` for both Qwen sizes, both Moondream models, and both Cohere sizes. Exercise Parakeet v3's `.nemo` path separately. Rebuild from a local snapshot using `--checkpoint-dir` and check that its files remain unchanged after success and failure.

For Cohere, use an original snapshot with the compact `alignment_head_config` keys. Interrupt conversion after the generated `.cohere-input` directory appears. Retry the same preset and verify that the run reclaims its staging directory, produces the Q8_0 model, and leaves the original snapshot and the other preset's staging untouched. The [source conversion tests](../../src/fetch/source.rs) cover staging ownership and the generated config aliases.

For each rebuilt model, open the retained F16 and resulting Q8_0 artifacts through `transcribe-file` and the actual daemon worker. Follow the [reference comparison procedure](#recommended-ab-procedure) on the same audio, including silence and chunk-boundary speech. Keep known runtime quality limitations open until these comparisons establish a change.

Check [cache reuse and retention](../running.md#source-rebuild) with conversion tools and network disabled. Separately force a rebuild and inject conversion or quantization failure. The previous completed artifact must remain usable. Read back `parakit cache list` and confirm named-preset startup selects that model. Keep generated models and reports in ignored test directories.

## Cleaning Corpus Replay

Use [rule previews](../cleaning-rules.md#inspect-and-test) to reproduce a changed transcript. Disable candidate passes one at a time to isolate the cause. Add cases for the intended repair and related text that should stay intact in [the rule tests](../../src/rules/tests.rs) or [pipeline regressions](../../tests/cleaning_regressions.rs).

Replay historical JSONL logs with the audit example.

```bash
cargo run --no-default-features --features bundled --example audit-cleaning -- \
  "$HOME/.parakit/logs" \
  --profile safe \
  --output target/tmp/cleaning-safe.json
```

Run it again with `--profile aggressive` when changing an aggressive-only pass. Compare record counts, changed-from-raw counts, agreement with historical output, per-pass activation counts, and every retained difference example. A lower rule count or a larger changed-text count is not a quality metric; preservation of intended meaning and per-pass precision are.

Use `--keep-trailing-period` for [prose-oriented output](../cleaning-rules.md#profiles) and `--number-threshold VALUE` to replay a different [number threshold](../cleaning-rules.md#threshold-and-adjacent-numbers).

`audit-cleaning` runs built-in rules without loading `config.toml`. Pass profile, threshold, trailing-period, and disabled-rule choices explicitly. To test `cleaning.repetition_exceptions`, `[[rules.user]]` or `[replacements]`, run `parakit --config PATH rules test "your transcript"` with the file used for dictation.

The report retains up to `--max-examples` rows (default 40) where the replay differs from the historical `cleaned` text. Rows without that text count toward `missing_historical_cleaned` and never appear as examples. Set the limit to at least `differs_from_historical_cleaned` from the first run to review every difference. The limit leaves aggregate counts unchanged.

Number-rule invariants and personal vocabulary handling are in [cleaning rules](../cleaning-rules.md#numbers). Cover both preservation and nearby exact counts in the existing regression matrix.

Before adding a built-in rule or exception, count hits over a log replay. For merge acceptance, compare the candidate with the released cleaner over the same corpus and settings. When simplifying an existing rule, also compare with the branch baseline. Inspect every changed row for meaning. Keep raw logs and generated excerpts in ignored storage.

For changes to backreference matching, run `cargo test --lib fancy_regex_failure_fails_open_to_the_original_transcript`. It forces the backtrack budget to zero and checks that the cleaner preserves the original text, reports a failure, and clears partial rule hits.

## Runtime Smoke Checks

Run the foreground daemon with [isolated state](model-validation.md). Run daemon and IPC checks sequentially. Test a terminal, browser text field, editor buffer, chat application and rich-text editor.

- Hold each shortcut for 3 to 5 seconds. Verify one start and one stop for both release orders of Control and Space. Check that rapid double presses leave the shortcut usable.
- Both Qwen [dictation shortcuts](../running.md#context-shortcut) should suppress literal Space. Releasing Alt or Option during recording must preserve the mode selected at key-down and keep recording.
- Toggle [context on the original shortcut](../models/qwen3-asr.md#prior-dictation-context) in both directions, restarting each time. Verify both shortcuts after each restart.
- On backends that register shortcuts, reserve the optional chord in another app before startup. Verify a warning and a working original shortcut. On Windows, check that [Right Alt and AltGr](../windows-desktop.md#hotkey) combinations are consumed without recording while the chord is registered.
- Run the [per-model shortcut tests](model-validation.md#physical-desktop-checks). Check Parakeet as well as Cohere with fallback disabled and enabled.
- Change focus before insertion. Confirm the new target receives no paste.
- Check that short speech gets padded and transcribed, with ordinary inference below one second. Silence must leave history and the receiving application unchanged.
- Verify that `--quiet` suppresses stdout while warnings still reach stderr and sounds still play. Check that `--no-sounds` silences the cues.
- Enable [logging](../logging.md#enable-logging) and verify that raw and cleaned text reach the log and the daemon keeps running.

Test both ways of releasing PTT after [idle offload](../running.md#idle-model-offload).

1. Hold PTT through reload, speak and release. Confirm that early speech survives, readiness precedes the listening cue and insertion happens once.
2. Release PTT immediately during reload. Confirm that the queued capture completes once without a late listening cue.

Restore a missing model before the next PTT, then check status and history. Check stop/restart and sleep/wake on the native desktop. Verify [sound cues](../running.md#logging-and-sounds) on failed readiness and silence. Headless tests cover cue ordering and cancellation. Observe playback, physical input and insertion on the native desktop. Mark unobserved checks and unavailable backends pending.

On macOS, an opt-in acoustic control plays two WAVs through the speakers and records them through the production CPAL/Rubato microphone path. It checks three successive captures (first WAV, second WAV, first WAV), retains only text and signal measurements, and can measure the real speaker cues. This does not synthesize or validate the physical global hotkey. Use public speech WAVs, an active desktop with microphone permission, and repository-local model, WAV, and report paths. The report file must already exist.

Check fixture signal levels before acoustic runs. Create level-adjusted playback copies as needed and record the source fixture and gain.

```bash
mkdir -p target/tmp/live-audio
touch target/tmp/live-audio/capture.json
PARAKIT_LIVE_MODEL=target/tmp/models/model.gguf \
PARAKIT_LIVE_DEVICE=gpu \
PARAKIT_LIVE_WAV=target/tmp/first.wav \
PARAKIT_LIVE_SECOND_WAV=target/tmp/second.wav \
PARAKIT_LIVE_REPORT=target/tmp/live-audio/capture.json \
PARAKIT_LIVE_CUES=1 \
CRISPASR_FC_PW_Q8=0 CRISPASR_FC_FUSED_QKV=0 CRISP_AUDIO_WINDOWED_ATTN=1 \
  cargo test --release --features metal --bin parakit \
  daemon::audio::live_smoke::speaker_wav_through_live_capture -- --ignored --nocapture
```

Use `PARAKIT_LIVE_DEVICE=cpu` for CPU. Omit `PARAKIT_LIVE_CUES` to skip cue playback. Inspect the report even on failure: silent input, insufficient acoustic volume, and recognition failure are different outcomes. Compare the transcripts with the WAVs and inspect the following quiet capture for leftover samples. This test does not save microphone audio.

### Native Microphone Worker

Use the [native isolation setup](model-validation.md#macos-cpu-and-metal) and a fresh report destination. Place a model and an audible, complete-sentence WAV at the paths below, or edit the two fixture variables. The report file must exist; its sibling `.logs` directory must not already exist.

```sh
mkdir -p target/tmp/native-worker
printf '{}\n' > target/tmp/native-worker/cpu.json
export PARAKIT_LIVE_MODEL="$PWD/target/tmp/native-worker/model.gguf"
export PARAKIT_LIVE_WAV="$PWD/target/tmp/native-worker/speech.wav"
export PARAKIT_LIVE_REPORT="$PWD/target/tmp/native-worker/cpu.json"
export PARAKIT_LIVE_DEVICE=cpu
export PARAKIT_LIVE_CUES=1
cargo test --features metal --bin parakit \
  microphone_coordinator_worker_reloads_after_idle -- \
  --ignored --nocapture --test-threads=1
```

Select `gpu` and a fresh report path for Metal. `PARAKIT_LIVE_SECOND_WAV` optionally adds another loaded/offloaded pair. Inspect the recorded transcripts and speech-boundary result.

Set `PARAKIT_LIVE_REQUIRE_MATCHING_EDGES=1` to fail the test when the first or last recognized words change after reload. Without it, boundary matching is reported separately from pipeline acceptance.

For allocation context, see [memory accounting and measurement](memory.md).

### Clipboard Checks

Portable tests cover snapshot format selection, unavailable formats versus real read errors, complete payload comparisons, restoration retry, sentinel recognition, and insertion reports/notifications. Native `doctor --deep` transactions still need an interactive desktop; follow the [Linux](../linux-desktop.md#deep-doctor-check), [macOS](../macos-desktop.md#doctor---deep), or [Windows](../windows-desktop.md#doctor---deep) procedure.

Use controlled text, HTML/text alternatives, images, copied files, and an empty clipboard. Independently read back restored contents: compare HTML and its text alternative, file paths/order, and image dimensions/pixels. Exercise failed cleanup and a newer competing copy where reproducible, checking the macOS diagnostic's [sentinel ownership limits](../macos-desktop.md#doctor---deep). Source checks and SDK-less cross-target compilation do not establish native clipboard serialization or GUI cleanup.

TODO: Reproduce a hung X11 clipboard owner and design bounded snapshot reads that preserve the prior clipboard. Arboard reads formats sequentially and its public API does not distinguish a read timeout from an unavailable format.

On a native Linux desktop, exercise direct typing and guarded paste with physical modifier/focus changes, key-probe failures, keyboard-map changes, readiness-error reconnection and clipboard-manager handoffs. On Windows, include clipboard-generation changes and delayed rendering with a native clipboard manager or RDP.

### Linux IBus and X11

Prepare an isolated GNOME Wayland session using the [Linux input-source setup](../linux-desktop.md#ibus-setup), with a disposable text field focused. Confirm the receiving application uses native Wayland, unset `DISPLAY`, and record actual field contents and clipboard readback. Test GTK, Chrome, VS Code, and supported Ghostty/tmux configurations separately; record XWayland results as a different route.

Use private D-Bus/IBus and XDG state. Register components with the binary under test's `ibus install --component-dir target/tmp/ibus-components` and point the private IBus process's `IBUS_COMPONENT_PATH` at that directory. Exercise installation, upgrade, and removal there; compare unrelated input sources and shortcuts before and after.

The opt-in attach/input regression compiles `tests/native/ibus_attach.c` with `cc` and `pkg-config`; it needs IBus development headers but no session bus. The worker checks use controlled inference with production insertion: run the native worker in that private IBus session and the X11 worker separately on an isolated X11 display.

```bash
cargo test --bin parakit daemon::desktop::ibus::native::tests::native_attach_errors_warn_once_and_allow_recovery -- --ignored --exact
env -u DISPLAY cargo test --bin parakit daemon::worker::tests::live_native_worker_inserts_without_x11 -- --ignored --exact
cargo test --bin parakit daemon::worker::tests::live_x11_worker_pastes_into_focused_field -- --ignored --exact
```

Independently verify Unicode and selection replacement in the receiving application; a submitted commit or passing worker assertion does not prove reception. Check clipboard preservation on native delivery with retention enabled too. Exercise the [focus and delivery rules](../running.md#focus-changes) during recording, inference, and submission, including helper, daemon, and IBus restarts. Check both PTT release orders, repeats, lost releases, terminal tabs/newlines, and password/PIN fields. Ordinary typing, Compose/dead keys, and a non-US layout/variant must remain usable with the daemon unavailable.

### History picker

Use an isolated daemon with non-sensitive transcripts and exercise the [history commands](../running.md#daemon-control) in a terminal, a pipe, plain mode, quiet mode, and full-text mode. Check long wrapped previews, scrolling, resizing, cancellation, and terminal restoration after successful copies and errors.

While one entry is selected, add dictations and confirm preview and clipboard copy still refer to that entry. Check disabled/empty history, eviction, daemon restart, and oversized full-text responses without truncation or substitution. An oversized preview must still allow copying the selected entry with Enter. Force a clipboard failure, verify the picker remains open, retry, and independently read the actual clipboard through its supported platform route.

### Ordered audio

Repeat `--audio` in the [WAV helper](#wav-quality-target) or `--simulate-ptt-audio` in [worker simulation](#ptt-worker-simulation) to check an ordered sequence. Simulation replays the full sequence before each idle interval and checks that a failed dictation preserves the preceding successful history entry. Use the [native Qwen short/long/short case](model-validation.md#qwen-options-long-input-and-reload).
