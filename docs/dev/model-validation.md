# Native model validation

Run the matrix on each available native backend. Record the commit, OS, hardware, backend, command logs, and physical observations. Mark unavailable devices and unperformed physical checks as pending.

Initialize the submodules and place `laptop-fixtures.zip` under `target/tmp/new-models/`. Use the copy in `local-scratch/` if available, or request the archive from the maintainer. It contains speech, resampling, boundary, silence, and noise fixtures, including public FLEURS clips. Preserve the attribution in its `README.txt`. Keep models and test state inside the checkout.

## Shared test matrix

Run Q8_0 and Q6_K for every [preset](../running.md#model-presets) on each tested backend. Start with an empty isolated model directory to exercise first-time acquisition. Install the [quantizer](../build.md#install-the-q6_k-quantizer) for the Q6_K files of the presets that are not hosted as Q6_K; both Cohere Transcribe 2 presets download theirs. Keep the command output and exit status for each case.

Compare the [WAV helper](quality.md#wav-quality-target) and [worker simulation](quality.md#ptt-worker-simulation) on the same inputs. The 16 kHz `short.wav` bypasses resampling. Its upsampled derivatives cover 44.1 kHz mono, 48 kHz stereo downmix, and full and partial 1024-frame source blocks. Run `cargo test resampl` on each host to check chunk and tail drain, reset and reuse, callback parity, recording boundaries, and the 16 kHz bypass.

Keep build and doctor output, native inference diagnostics, and [JSONL session-device metadata](../logging.md#transcription-record-fields). Confirm accelerator use with the [GPU validation checks](quality.md#gpu-feature-validation). Follow the [memory measurement procedure](memory.md#measuring-memory) on each tested backend.

## macOS CPU and Metal

Install the [native build prerequisites](../build.md). These commands build an isolated Metal-capable release binary and WAV helper. Test Metal (`gpu`) first, then CPU (`cpu`).

~~~bash
export CARGO_TARGET_DIR="$PWD/target/tmp/new-models/cargo-macos"
export XDG_CACHE_HOME="$PWD/target/nm-cache"
MODELS_DIR="$PWD/target/tmp/new-models/macos/models"
CONFIG_PATH="$PWD/target/tmp/new-models/macos/config.toml"
PATH_FLAGS=(--config "$CONFIG_PATH" --models-dir "$MODELS_DIR")
export GGML_METAL_PIPELINE_CACHE="$PWD/target/tmp/new-models/macos/metal-cache"
mkdir -p "$XDG_CACHE_HOME" "$MODELS_DIR" "$GGML_METAL_PIPELINE_CACHE"
printf '# Isolated native validation\n' > "$CONFIG_PATH"
git rev-parse HEAD > target/tmp/new-models/macos/commit.txt
sw_vers > target/tmp/new-models/macos/os.txt
system_profiler SPHardwareDataType SPDisplaysDataType > target/tmp/new-models/macos/hardware.txt
cargo build --locked --release --features metal,quantizer \
  --bin parakit --bin crispasr-quantize --example transcribe-file
BIN="$CARGO_TARGET_DIR/release/parakit"
HELPER="$CARGO_TARGET_DIR/release/examples/transcribe-file"
FIXTURES=target/tmp/new-models/fixtures
FIXTURE_ZIP=target/tmp/new-models/laptop-fixtures.zip
mkdir -p "$FIXTURES"
unzip -o "$FIXTURE_ZIP" -d "$FIXTURES"
"$BIN" "${PATH_FLAGS[@]}" doctor --verbose > target/tmp/new-models/macos/doctor.txt 2>&1
~~~

Choose a short cache root for the [daemon control socket](../configuration.md#xdg_runtime_dir). The Metal cache override isolates the shader archive from the installed daemon's cache.

~~~bash
PRESETS=(parakeet-v2 parakeet-v3 parakeet-ultra parakeet-redux qwen3-asr-0.6b qwen3-asr-1.7b cohere-transcribe-2-nano cohere-transcribe-2)
QUANTS=(q8_0 q6_k)
DEVICES=(gpu cpu)
AUDIO=() WORKER_AUDIO=()
for file in short resample-44100-mono resample-48000-stereo resample-full-block-48000 resample-partial-block-48000; do
  AUDIO+=(--audio "$FIXTURES/$file.wav")
  WORKER_AUDIO+=(--simulate-ptt-audio "$FIXTURES/$file.wav")
done
record() {
  name=$1
  shift
  if "$@" > "$RUN/$name.out" 2> "$RUN/$name.err"; then printf '0\n' > "$RUN/$name.exit"; else printf '%s\n' "$?" > "$RUN/$name.exit"; fi
}
for preset in "${PRESETS[@]}"; do
  for quant in "${QUANTS[@]}"; do
    RUN="target/tmp/new-models/macos/matrix/$preset-$quant"
    mkdir -p "$RUN"
    record fetch "$BIN" --models-dir "$MODELS_DIR" fetch --model-preset "$preset" --quantize "$quant"
    for device in "${DEVICES[@]}"; do
      OPTIONS=(--model-preset "$preset" --quantize "$quant" --device "$device" --threads 8)
      record "$device-file" "$HELPER" --models-dir "$MODELS_DIR" "${OPTIONS[@]}" --warmup --repeat 2 "${AUDIO[@]}"
      record "$device-worker" "$BIN" "${PATH_FLAGS[@]}" start --verbose "${OPTIONS[@]}" --no-cleaning --no-sounds --model-idle-minutes 0 "${WORKER_AUDIO[@]}" --log-dir "$RUN/$device-jsonl"
      if [[ $preset == qwen3-asr-* ]]; then
        OPTIONS+=(--language en --qwen-max-new-tokens 4096)
        record "$device-sequence" "$HELPER" --models-dir "$MODELS_DIR" "${OPTIONS[@]}" --warmup --audio "$FIXTURES/short.wav" --audio "$FIXTURES/repeated-speech-270s.wav" --audio "$FIXTURES/short.wav"
        record "$device-reload" "$BIN" "${PATH_FLAGS[@]}" start --verbose "${OPTIONS[@]}" --no-cleaning --no-sounds --model-idle-minutes 1 --simulate-ptt-repeat 2 --simulate-ptt-idle-seconds 63 --simulate-ptt-audio "$FIXTURES/short.wav" --log-dir "$RUN/$device-reload-jsonl"
      fi
    done
  done
done
~~~

## Windows CPU and supported GPU backends

Set up the [Windows toolchain and build scripts](../../scripts/windows/README.md). Test CPU and each available GPU backend. Record the reason for any pending backend.

Verify `cargo run -- --help` and `cargo test resampl` from a fresh developer shell without a Parakit installation, bundle, native build directory, or external BLAS runtime directory on the inherited PATH. Cargo supplies staged runtime DLLs through the build script's `OUT_DIR/bin` link-search directive. Keep separately installed toolkit runtimes on PATH when the build does not bundle them. The bundle checks below add a DLL directory explicitly, so they do not validate this Cargo loader path.

Windows daemons for the same user share a lock and named pipe even with separate model and configuration paths. `doctor` checks that lock. Save the current daemon's settings and stop it before testing daemon startup or running `doctor`. [Worker simulation](quality.md#ptt-worker-simulation) bypasses both the lock and the pipe.

For Vulkan in a deep checkout, replace the first assignment below with the [short `CARGO_TARGET_DIR` setting](../../scripts/windows/README.md#backend-requirements). The bundle and WAV helper both append the backend name to this path.

~~~powershell
$env:CARGO_TARGET_DIR = Join-Path $PWD "target\native"
$ModelsDir = Join-Path $PWD "target\tmp\new-models\windows\models"
$ConfigPath = Join-Path $PWD "target\tmp\new-models\windows\config.toml"
$ParakitPaths = @("--config", $ConfigPath, "--models-dir", $ModelsDir)
New-Item -ItemType Directory -Force (Split-Path $ConfigPath), $ModelsDir | Out-Null
[System.IO.File]::WriteAllText($ConfigPath, "# Isolated native validation" + [Environment]::NewLine)
git rev-parse HEAD | Out-File "target\tmp\new-models\windows\commit.txt"
Get-CimInstance Win32_OperatingSystem | Out-File "target\tmp\new-models\windows\os.txt"
Get-CimInstance Win32_ComputerSystem | Out-File "target\tmp\new-models\windows\hardware.txt"
Get-CimInstance Win32_VideoController | Out-File "target\tmp\new-models\windows\hardware.txt" -Append
$Backends = @("cpu") # Add vulkan or cuda only when its SDK and supported device are available.
foreach ($Backend in $Backends) { .\scripts\windows\build.ps1 --backend $Backend --with-quantizer --no-install }
~~~

Extract a fresh bundle on each run so stale DLLs cannot hide omissions. Use its DLL directory on the process `PATH` and build the matching WAV helper. [Windows quantizer options](../../scripts/windows/README.md#install-the-q6_k-quantizer)

~~~powershell
$Fixtures = Join-Path $PWD "target\tmp\new-models\fixtures"
$FixtureZip = Join-Path $PWD "target\tmp\new-models\laptop-fixtures.zip"
New-Item -ItemType Directory -Force $Fixtures | Out-Null
Expand-Archive -Path $FixtureZip -DestinationPath $Fixtures -Force
$Presets = @("parakeet-v2", "parakeet-v3", "parakeet-ultra", "parakeet-redux", "qwen3-asr-0.6b", "qwen3-asr-1.7b", "cohere-transcribe-2-nano", "cohere-transcribe-2")
$Quants = @("q8_0", "q6_k")
$Files = @("short", "resample-44100-mono", "resample-48000-stereo", "resample-full-block-48000", "resample-partial-block-48000")
$Audio = $Files | ForEach-Object { "--audio"; Join-Path $Fixtures "$_.wav" }
$WorkerAudio = $Files | ForEach-Object { "--simulate-ptt-audio"; Join-Path $Fixtures "$_.wav" }
$OriginalPath = $env:PATH
$OriginalGenerator = $env:CMAKE_GENERATOR
foreach ($Backend in $Backends) {
    $Run = Join-Path $PWD "target\tmp\new-models\windows\$Backend"
    $Bundle = Join-Path $PWD "target\parakit-windows-x86_64-$Backend"
    $Extract = Join-Path $Run ("extracted-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force $Run | Out-Null
    Compress-Archive -Path (Join-Path $Bundle "*") -DestinationPath (Join-Path $Run "bundle.zip") -Force
    Expand-Archive -Path (Join-Path $Run "bundle.zip") -DestinationPath $Extract
    $env:PATH = "$Extract;$OriginalPath"
    $Bin = Join-Path $Extract "parakit.exe"
    $Features = switch ($Backend) { "cpu" { @() } "cuda" { @("--features", "cuda") } "vulkan" { @("--features", "vulkan") } }
    $HelperTarget = Join-Path $env:CARGO_TARGET_DIR $Backend
    if ($Backend -ne "cpu") { $env:CMAKE_GENERATOR = "Ninja" }
    cargo build --locked --release @Features --example transcribe-file --target-dir $HelperTarget
    $env:CMAKE_GENERATOR = $OriginalGenerator
    & $Bin @ParakitPaths doctor --verbose *> (Join-Path $Run "doctor.txt")
    $Device = if ($Backend -eq "cpu") { "cpu" } else { "gpu" }
    $Helper = Join-Path $HelperTarget "release\examples\transcribe-file.exe"
    foreach ($Preset in $Presets) {
        foreach ($Quant in $Quants) {
            $Case = Join-Path $Run "$Preset-$Quant"
            New-Item -ItemType Directory -Force $Case | Out-Null
            & $Bin --models-dir $ModelsDir fetch --model-preset $Preset --quantize $Quant *> (Join-Path $Case "fetch.txt"); $LASTEXITCODE | Out-File (Join-Path $Case "fetch.exit")
            $Options = @("--model-preset", $Preset, "--quantize", $Quant, "--device", $Device, "--threads", "8")
            & $Helper --models-dir $ModelsDir @Options --warmup --repeat 2 @Audio *> (Join-Path $Case "file.txt"); $LASTEXITCODE | Out-File (Join-Path $Case "file.exit")
            & $Bin @ParakitPaths start --verbose @Options --no-cleaning --no-sounds --model-idle-minutes 0 @WorkerAudio --log-dir (Join-Path $Case "worker-jsonl") *> (Join-Path $Case "worker.txt"); $LASTEXITCODE | Out-File (Join-Path $Case "worker.exit")
            if ($Preset -like "qwen3-asr-*") {
                $Case = Join-Path $Run "context-$Preset-$Quant"
                New-Item -ItemType Directory -Force $Case | Out-Null
                $Options += @("--language", "en", "--qwen-max-new-tokens", "4096")
                & $Helper --models-dir $ModelsDir @Options --warmup --audio (Join-Path $Fixtures "short.wav") --audio (Join-Path $Fixtures "repeated-speech-270s.wav") --audio (Join-Path $Fixtures "short.wav") *> (Join-Path $Case "sequence.txt"); $LASTEXITCODE | Out-File (Join-Path $Case "sequence.exit")
                & $Bin @ParakitPaths start --verbose @Options --no-cleaning --no-sounds --model-idle-minutes 1 --simulate-ptt-repeat 2 --simulate-ptt-idle-seconds 63 --simulate-ptt-audio (Join-Path $Fixtures "short.wav") --log-dir (Join-Path $Case "reload-jsonl") *> (Join-Path $Case "reload.txt"); $LASTEXITCODE | Out-File (Join-Path $Case "reload.exit")
            }
        }
    }
    $env:PATH = $OriginalPath
}
~~~

Run the [Rust validation loop](quality.md#rust-validation-loop) in the Windows checkout too, including the cleaner regression tests.

### Windows installation lifecycle

Complete these checks natively for CPU and each available GPU backend, in addition to the bundle/model matrix above. Use disposable source checkouts, separate Cargo homes and targets, and custom install roots. Use `--config` with an existing test config and `--models-dir` with an isolated model directory as in the matrix. Keep the ordinary installation and User PATH out of these checks.

Keep the isolated `CARGO_HOME` short too: Cargo nests Git checkouts and submodules beneath it, which can exceed Windows path limits before compilation. For example, use `target\h` instead of nesting the Cargo home under the evidence directory.

- Install from Git and from a populated local checkout with `cargo install --locked`, using the backend's toolchain and features. Unset `CRISPASR_LIB_DIR` and `CRISPASR_SRC_DIR` for the bundled case. Record the source revision, Cargo installation metadata, commands, and exit statuses. Cargo installs executables only; retain required external BLAS/CUDA runtimes on the test process's PATH, or validate their packaging through the bundle route separately.
- Move each install prefix to a path containing spaces. From outside the disposable checkout, with test processes stopped, temporarily rename its original source checkout, Cargo home, and build directories, restoring them afterward. Remove those build/bundle directories and explicit CrispASR library overrides from the test environment while retaining approved system/toolkit runtime paths. Inspect direct and transitive PE dependencies: bundled inference must not import CrispASR/ggml DLLs or resolve dependencies from hidden build paths.
- Invoke the relocated executable by its full path. Check `--version` against `Cargo.toml`, then run the [pinned WAV simulation](quality.md#ptt-worker-simulation) and [cleaned worker parity](quality.md#cleaned-worker-parity). Check nonspeech rejection and record device diagnostics using the [matrix criteria](#shared-test-matrix).
- Exercise cold hosted Q8_0 acquisition without conversion tools while preserving the runtime DLL paths. Run the [Q6_K acquisition and cache checks](#qwen-options-long-input-and-reload) and verify that cached `--from-source` artifacts also work offline without conversion tools.
- Compare the isolated model directory before and after the Rust suite and acquisition checks. The Rust suite and failed preparation must preserve existing cached artifacts; test fixtures must stay in their private directories. Successful acquisition must leave no partial-download or quantization staging files. Read back the installed executable's `cache list`; an empty or unknown mock GGUF entry is not a prepared model.
- Reinstall into the relocated Cargo root, confirm replacement by invoking the resulting executable, then uninstall and verify that Cargo's installation list and executable paths are clear. For [bundle installation](../../scripts/windows/README.md#install-an-existing-bundle), pass `-InstallDir` and `-NoUserPath` to `install.ps1` with the test prefix; check manifest files, removal of stale backend DLLs on upgrade, and preservation of the previous test installation after a failed replacement.

## Qwen options, long input, and reload

Use the language, token, and chunking controls described in the [Qwen3-ASR guide](../models/qwen3-asr.md). Keep Qwen attention overrides unset for acceptance; the default and diagnostic alternatives are described in the [Qwen comparison procedure](quality.md#qwen-and-moondream-comparisons).

The short/270-second/short sequence and reload commands use forced English and a 4096-token budget. Verify that the reopened engine reapplies those options, then repeat reload with language and token budget unset to check the default automatic language and 512-token budget. The long fixture repeats public JFK speech for memory and chunk-boundary stress. Compare its clipped ending with the waveform and reference. Check short-input parity separately.

Also record default auto/512, forced German on `fleurs-de_de-0.wav`, and forced English on `fleurs-en_us-422.wav` (containing the spoken word "language"). Use a budget of 1 for a separate failure-path check: readiness should complete, while actual transcription fails without a successful JSONL row or history entry.

Run the [ordered-audio checks](quality.md#ordered-audio) on native hosts. Evaluate ordinary reload parity and [prior-dictation context](../models/qwen3-asr.md#prior-dictation-context) separately.

For every preset and precision, also check representative longer speech, silence, repeats, and idle offload/reload through the helper and worker. Use the 29/30/31-second boundary fixtures for both Qwen sizes. A worker no-speech error on silence must leave history and insertion unchanged.

Record first-time [Q6_K acquisition](../running.md#model-presets). Repeat fetching and startup with the network disabled, F16 unavailable, and the quantizer removed from beside Parakit and from the process `PATH`.

Use `silence.wav` and `noise-only.wav` as synthetic controls for unwanted insertion and history changes. For `quiet-rms26-complete.wav`, `quiet-rms26-complete-lowgain.wav`, `human-speech-noise-tail.wav`, and `quiet-loud-quiet.wav`, use the fixture README to check expected opening and closing phrases and tail behavior. Listen when the transcripts disagree.

## Cohere controls and reload

- Run both Cohere presets with an English speech fixture containing audible fillers or repetitions. Run the [native modes](../configuration.md#cohere-transcription) on the same clip with Parakit cleaning disabled. Compare raw text against the recording. Repeat with `--language en` and with automatic detection.
- Replay a clip after idle offload. Check that the worker reopens the intended model and retains the configured language and mode. In non-verbose mode, check stderr for errors and warnings while confirming that routine Cohere loader lines from [the reload filter](architecture.md#state-machine) stay quiet.
- On a bundled CPU-only build, replay the same clip with `--device auto` and `--device cpu` at a small nondefault thread count such as `--threads 2`. Confirm CPU selection in the verbose Cohere loader output and compare the transcripts. If measuring native thread use, inspect the compute threads during inference. The thread count in the startup banner reports the request.
- Use [checkpoint conversion acceptance](quality.md#checkpoint-conversion-acceptance) for Cohere source rebuilds, interruption recovery, and cache reuse.

## Physical desktop checks

Use isolated configuration for the tested preset, precision, device, and Qwen options. Check both Qwen sizes, Cohere Transcribe 2 Nano, and Parakeet Ultra with both precisions on each available native device path. Follow the general [desktop smoke checks](quality.md#runtime-smoke-checks) as well.

1. Dictate a sentence with a negation, number, and the word language. Confirm one insertion, inspect the transcript, and repeat with normal cleaning enabled.
2. Launch the daemon with `--config` and `--models-dir` on the start command. Change `daemon.threads` in that file and run `parakit restart` without path flags. Verify the new PID, thread count, saved selection and Qwen options with `parakit status --verbose`. Repeat with a different thread count to check that the second replacement still reads the same file.
3. Record quiet speech, breathless speech, and nonspeech with real fan, keyboard, breathing, or microphone handling sounds. Record the environment and listen to disagreements. Do not add or assume a new VAD or rejection rule from these checks.
4. With Cohere Nano, verify the [extra shortcut](../running.md#context-shortcut) starts no capture by default. Set `hotkey.context_fallback = true` and restart. Verify one ordinary dictation per press and release cycle with either shortcut, and repeat with transcript history disabled.
5. With Qwen 1.7B, enable transcript history and use the default Qwen context settings with fallback enabled. Dictate once with the original shortcut. Hold the extra shortcut for a follow-up longer than one second and check for nonzero `context_chars` in verbose output.
6. With Parakeet Ultra, verify `--language en` warns while startup and dictation succeed.

Check status, history, logs, and inserted text after each run. Mark each item pass, fail, or pending with evidence. Listen to the actual recordings to adjudicate recognition; follow the [reference comparison procedure](quality.md#recommended-ab-procedure) when outputs disagree. VRAM-pressure tests and physical stop-to-insert p50/p95 measurements are separate runs.

Keep outputs and hardware/backend details under `target/tmp/new-models`. Exclude model files when sharing results.
