# Running parakit

The daemon runs in the foreground by default. Use `parakit start` when passing daemon flags, or choose [background mode](#background-use) for daily dictation.

## First Run

```bash
parakit doctor
```

Run `parakit doctor` from your [Linux](linux-desktop.md), [macOS](macos-desktop.md), or [Windows](windows-desktop.md) desktop session. It checks hotkey access, the microphone, insertion support, and whether a daemon already holds the startup lock. It exits `0` when checks pass and `1` when a check blocks startup.

Doctor reads the GGUF backend metadata for a configured local model or a cached copy of the selected preset and precision. It skips downloads and weight loading. If an uncached preset needs local Q6_K preparation and the [quantizer](build.md#install-the-q6_k-quantizer) is missing, doctor tells you how to install it. Bundled builds also check whether an explicitly requested GPU is visible.

```bash
parakit doctor --verbose
parakit doctor --deep
```

If a check fails, rerun the same command with `--verbose`, keeping any path and backend options. Use either `--verbose` or `--quiet` before or after the command. `parakit doctor --quiet` runs the same checks with the normal report suppressed. The deep insertion check depends on the desktop backend.

Startup takes the lock and checks the hotkey and insertion backends before opening the microphone or acquiring a model. The [control endpoint](#daemon-control) starts before model preparation and loading. The startup banner shows the daemon version, model, precision, file size and microphone. The ready line appears after the model warms.

Start with `parakit` once checks pass. Hold `Ctrl+Space` on Linux and Windows, or `Left Control+Space` on macOS. Speak while holding the shortcut and release it to insert. Foreground dictation shows the raw and cleaned transcripts when cleaning changes the text. Use `--verbose` for audio formats, native loader diagnostics, and timings.

```bash
parakit start --verbose
parakit start --threads 8 --verbose
```

`daemon.verbose` saves the startup and doctor preference. See [configuration options](config_reference.toml) for its scope and precedence.

Inference uses the [configured or computed thread count](config_reference.toml). CPU quotas and affinity can reduce the available count, and an explicit `--threads` value can oversubscribe the machine.

A completed transcription in verbose mode reports `release_to_worker`, `infer`, `clean`, `insert`, `worker`, and `total` in milliseconds. `release_to_worker` covers audio finalization and queue wait. `worker` covers reload, inference, cleaning, logging, and insertion. `total` spans capture stop to worker completion, including blocked or copied-only insertion. The last two timings end at worker completion, regardless of when the receiving application displays the text.

## Context Shortcut

Hold `Ctrl+Left Alt+Space` on Linux and Windows or `Left Control+Left Option+Space` on macOS to [give Qwen context from recent dictations](models/qwen3-asr.md#prior-dictation-context). Parakit selects the mode when you press Space. Releasing Alt or Option keeps that mode active. Release Control or Space to stop recording.

Other models leave this shortcut off by default. To use it for ordinary dictation, set `hotkey.context_fallback = true` in the [config file](configuration.md#file-location) and run `parakit restart`.

## Device Selection

GPU-capable builds default to `--device auto`. In `auto`, CrispASR asks ggml for the best backend device and falls back to CPU when no GPU backend is available. On hybrid laptops, ggml prefers a discrete GPU over an integrated GPU.

Select a [backend when building](build.md#crispasr-and-backends). At runtime, `--device` controls CPU/GPU use inside the installed build.

```bash
parakit start --device auto
parakit start --device cpu
parakit start --device gpu
```

`--device cpu` opens the session with GPU use disabled. `--device gpu` requests the GPU path and, on bundled builds, fails before model load if ggml reports no discrete or integrated GPU device. On system-library builds without the bundled ggml probe, `--device gpu` continues with a warning because parakit cannot verify device visibility before opening the session.

The Parakeet backend ignores CrispASR's device index. To select a device, limit visibility with [`CUDA_VISIBLE_DEVICES`](configuration.md#cuda_visible_devices) or [`GGML_VK_VISIBLE_DEVICES`](configuration.md#ggml_vk_visible_devices).

```bash
CUDA_VISIBLE_DEVICES=0 parakit start --device gpu
GGML_VK_VISIBLE_DEVICES=0 parakit start --device gpu
```

Use `parakit doctor --verbose` to list the compute devices visible to bundled ggml. Verbose daemon startup prints the requested mode and expected device, such as `device=auto -> Vulkan1 - NVIDIA GeForce RTX 4070 Laptop GPU [GPU] (7012 MiB free / 8188 MiB total)`.

## Background Use

```bash
parakit start --log-dir "$HOME/.parakit/logs" --quiet & disown
```

`--quiet` suppresses normal stdout, including startup lines and transcripts. Errors, warnings, and the [Q6 preparation notice](#model-presets) still go to stderr.

Launch from the [current Linux desktop session](linux-desktop.md#x11-sessions) or the [macOS terminal with parakit's permissions](macos-desktop.md#permissions).

To retain startup errors and warnings after closing the terminal, redirect stderr.

```bash
mkdir -p "$HOME/.local/state/parakit"
nohup parakit start --quiet >/dev/null 2>>"$HOME/.local/state/parakit/parakit.err" &
```

Use the [control commands](#daemon-control) to restart or stop the background process.

## Daemon Control

Control commands use the running daemon's [per-user socket or named pipe](configuration.md#xdg_runtime_dir) and reject `--config` and `--models-dir`. Pass those options to `start` when launching the daemon.

```text
parakit status
parakit status --verbose
parakit stop
parakit restart
parakit copy-last [N]
parakit history
parakit history --plain
parakit history --text N
parakit test-paste "hello from parakit"
```

`parakit status` reports the current phase, last transcript size, package versions, and cleaner revisions. `parakit --version` identifies the CLI binary launched by your shell. For upgrades, run `parakit stop` before replacing the binary, then start the new binary with your usual options. Older daemons use a different restart handshake. For a Windows bundle upgrade, follow the [bundle installation steps](../scripts/windows/README.md#install-an-existing-bundle).

Use `parakit status --verbose` to inspect the live PID, uptime, dictation count, microphone, model, device and effective settings. Linux also shows its hotkey and insertion backends. Some details become available after startup. See [residency and reload reporting](#idle-model-offload).

`parakit stop` allows up to five seconds for worker and insertion cleanup and reports success once the startup lock is released. It cancels any Q6_K conversion started by the daemon and removes the unfinished output. If the endpoint is unavailable while the lock is held, `status` reports a daemon that may be starting or stopping. `stop` looks for the endpoint during startup and waits for the lock during shutdown. If it times out, identify the daemon with `pgrep -af parakit` on Unix-like systems or `Get-Process parakit` on Windows and end that process.

`parakit restart` launches a replacement with the original arguments, working directory, and environment. The replacement checks the updated configuration against those arguments and runs the [same model checks as doctor](#first-run) before the original daemon shuts down. A failed check reports the error in the restart terminal and leaves the original daemon running. Once the checks pass, restart prints the replacement PID unless run with `--quiet`.

The daemon allows five seconds for these checks, or 20 seconds on macOS with Metal to allow for shader compilation. On macOS, even a CPU-only client waits up to 25 seconds for the restart reply.

The replacement uses the configuration it checked and starts a fresh in-memory history. Model downloads, model loading, and desktop initialization can continue after restart returns. If startup fails at this point, the replacement writes the error to its inherited stderr and attempts to show a desktop notification before exiting. Check `parakit status --verbose` for the new PID and readiness.

The replacement inherits stdout and stderr and runs in a separate process group. Use `parakit stop` to end it. If restart reports active Q6_K quantization, let preparation finish and retry.

With the endpoint absent and the lock free, `status` and `stop` exit successfully and print `parakit: not running` (`parakit: not running; nothing to stop` for `stop`), or nothing with `--quiet`. `restart`, `history`, `copy-last`, and `test-paste` require a running daemon. If `start` finds a responsive daemon already running, it exits successfully and reports any startup options it could not apply. To change launch flags or environment variables, run `parakit stop` and then `parakit start` with the new settings.

History holds recent transcripts from the current daemon session, including those whose insertion was blocked or failed. Transcripts that sanitize to whitespace are discarded. `copy-last` copies the newest transcript. For example, `parakit copy-last 3` copies the third-newest. Configure the capacity or turn history off with `daemon.transcript_history` in the [configuration reference](config_reference.toml).

In a terminal, `parakit history` opens a picker with the newest transcript selected. Use Up/Down to select an entry and PageUp/PageDown to scroll its preview. Enter copies the selected entry and closes the picker after success. Escape or Ctrl+C closes it without copying. Copy failures stay visible in the picker. If the daemon restarts or evicts the selected transcript, the picker reports that the original entry is unavailable.

Piped or redirected `history` output is a plain newest-first list. Use `--plain` for that list in a terminal, `--limit N` to cap the number of entries, or `--text N` to print one full transcript without clipboard access. `--quiet` also bypasses the picker. Full-text previews and output have a 64 KiB protocol limit. If text exceeds the limit, the command reports an error without truncation, and Enter can still copy the selected picker entry.

See [copying on GNOME Wayland](linux-desktop.md#insertion-selection-and-recovery).

`test-paste` exercises the configured [insertion path](#insertion), including content policy and target checks. To test a receiving app, start one of these delayed commands and focus an empty field in that app before the delay ends.

```bash
sleep 3 && parakit test-paste "hello from parakit"
```

```powershell
Start-Sleep -Seconds 3; parakit test-paste "hello from parakit"
```

## Idle Model Offload

The model releases its inference session after the configured idle interval. Set `daemon.model_idle_minutes` or pass `parakit start --model-idle-minutes N`. See the [configuration reference](config_reference.toml) for defaults and bounds.

The idle interval uses monotonic elapsed time. On systems where that clock pauses during suspend, the remaining interval continues after wake. An interval too large for the deadline representation keeps the model resident. [Rust clock behavior](https://doc.rust-lang.org/std/time/struct.Instant.html)

The interval starts when all pending recordings, transcriptions, and insertions finish, including silent captures and failures. Hotkeys, microphone policy, and control commands work throughout offload. Copying a transcript counts as insertion activity and restarts the interval. Viewing status or history leaves the interval running.

After offload, press PTT as usual. A three-note cue announces the reload, and recording begins while the model opens. When it is ready, parakit plays the listening tone if PTT is still held. If you released early, parakit queues the captured audio and skips the listening tone. Reload uses the same local file, thread count, and [device policy](#device-selection).

If opening fails at PTT start, parakit plays its two-pulse error cue and retries on release. If the retry fails, it plays the error cue again and reports the discarded dictation. The next PTT attempts another reload.

Before a bundled GPU reload, Parakit compares [estimated memory requirements](dev/memory.md#gpu-reload-accounting) with available memory. If there is too little, `auto` warns and uses the CPU until the next idle offload. Linux and macOS also attempt a desktop notification. With `--device gpu`, the reload fails and reports the free and required amounts.

If other workloads claim GPU memory after the check, a later allocation can still abort the daemon. Free GPU memory before reloading or set `model_idle_minutes = 0` to keep the model resident.

Parakeet and Cohere warm up with one second of synthetic audio on CPU or five seconds on GPU. Reload uses one second. Longer dictations can trigger backend compilation and allocate larger buffers on the first use of a new input shape. See [Qwen readiness](models/qwen3-asr.md#long-audio-and-inference) for its speech probe.

`parakit status --verbose` reports `loaded`, `loading`, or `offloaded`, the effective timeout, and the last reload error until a successful reload clears it. Residency is separate from the recording/transcribing phase. Queries never load the model. During startup, residency can be unavailable until the worker publishes its initial state.

For allocations that persist after offload, see [memory accounting](dev/memory.md#allocation-ownership).

## Model Cache

With no model selection, parakit uses Cohere Transcribe 2 Nano Q8_0. To keep using the former default, run `parakit start --model-preset parakeet-ultra` or set `daemon.model_preset = "parakeet-ultra"`. Startup acquires missing models automatically. Use `fetch` to download without starting the daemon. It prints the cached filename and a startup command. Use `--verbose` to see the path to the cached file.

```bash
parakit fetch
parakit fetch --force
parakit cache list
parakit cache dir
parakit start -m /path/to/model.gguf
```

`parakit cache` is shorthand for `parakit cache list`. It follows symlinks within the cache and skips dangling links. The list shows each model's path, GGUF type, and size, and labels the default Nano Q8_0 artifact. `parakit cache dir` prints the cache root.

Use `--models-dir DIR` to select a model cache for `fetch`, `cache`, `doctor`, preset startup and the `transcribe-file` example. Pass it on each invocation. By default, Linux and macOS use `$XDG_CACHE_HOME/parakit/models/` or `~/.cache/parakit/models/`, and Windows uses `%LOCALAPPDATA%\parakit\Cache\models\`.

For a preset, `fetch` includes `--models-dir` in the startup command if you supplied it. For a [custom download](#other-gguf-builds), it uses `--model` with the file path. Run the command from the same working directory if the path is relative. On Windows, copy the command for your shell. If the path contains `%` or `!`, `fetch` prints only the PowerShell command because Command Prompt can expand those characters.

The cache override does not affect an explicit model path. For `-m` or `daemon.model`, startup checks that the path names a regular file, including a symlink to a file, before checking hotkeys or opening the microphone. It resolves an absolute path for idle reloads. The path must be valid UTF-8, and the model loader validates the contents. See [model selection and precedence](config_reference.toml).

For offline use, fetch the preset on a connected machine and copy the directory printed by `parakit cache dir` to the new machine's cache. Preserve the directory layout. Alternatively, pass an approved GGUF path with `-m`.

### Download Progress And Recovery

During a GGUF download, the terminal shows bytes transferred and speed, plus an ETA when the size is known. `--quiet` or redirecting stderr hides the progress bar. Parakit announces quantization separately. Use `--verbose` for source URLs and converter output.

If the initial download stops, repeat the command without `--force`. Parakit uses a strong ETag or `Last-Modified` value to resume a `.part` file. A missing validator, a rejected range or inconsistent range bounds cause a fresh download. If the server limits how many bytes it sends at once, another retry can pick up where the transfer stopped.

If a cached file already exists, a normal fetch reuses it. To replace it, run `parakit fetch --force` with the same preset and precision or custom source. This discards the partial download and starts fresh. The old model stays available until the replacement finishes.

### Model Presets

Start with `parakit start --model-preset NAME` or set `daemon.model_preset`. The `start` and `fetch` commands and the `transcribe-file` example all accept `--preset` as an alias for `--model-preset`. To prepare a preset for later, run `parakit fetch --model-preset NAME`. `fetch` uses the arguments passed to it and ignores the daemon's model settings. See [custom sources](#other-gguf-builds) for `--file` and `--sha256`.

The experimental [Qwen3-ASR](models/qwen3-asr.md) presets support prior-dictation context. Cohere offers [clean and verbatim modes](configuration.md#cohere-transcription).

`parakit start -h` shows shared model options. Use `parakit start --help` to see `--qwen-max-new-tokens` and `--cohere-transcript-mode`. Parakit checks the value of each flag, then warns and ignores it if the selected model does not support it.

For Qwen and Cohere, see [source language](configuration.md#source-language) for `--language`, saved hints and migration from per-model settings.

| Preset | Hosted repository | Exact Q8_0 artifact |
| --- | --- | --- |
| `parakeet-v2` (English-only) | [cstr/parakeet-tdt-0.6b-v2-GGUF](https://huggingface.co/cstr/parakeet-tdt-0.6b-v2-GGUF) | `parakeet-tdt-0.6b-v2-q8_0.gguf` |
| `parakeet-v3` | [pszemraj/parakeet-tdt-0.6b-v3-gguf](https://huggingface.co/pszemraj/parakeet-tdt-0.6b-v3-gguf) | `parakeet-tdt-0.6b-v3-Q8_0.gguf` |
| `qwen3-asr-0.6b` | [cstr/qwen3-asr-0.6b-GGUF](https://huggingface.co/cstr/qwen3-asr-0.6b-GGUF) | `qwen3-asr-0.6b-q8_0.gguf` |
| `qwen3-asr-1.7b` | [cstr/qwen3-asr-1.7b-GGUF](https://huggingface.co/cstr/qwen3-asr-1.7b-GGUF) | `qwen3-asr-1.7b-q8_0.gguf` |
| `parakeet-ultra` | [cstr/parakeet-ultra-GGUF](https://huggingface.co/cstr/parakeet-ultra-GGUF) | `parakeet-ultra-q8_0.gguf` |
| `parakeet-redux` | [cstr/parakeet-redux-GGUF](https://huggingface.co/cstr/parakeet-redux-GGUF) | `parakeet-redux-q8_0.gguf` |
| `cohere-transcribe-2-nano` (450M, default) | [cstr/cohere-transcribe-2.0-nano-GGUF](https://huggingface.co/cstr/cohere-transcribe-2.0-nano-GGUF) | `cohere-transcribe-2-nano-q8_0.gguf` |
| `cohere-transcribe-2` (2B) | [cstr/cohere-transcribe-2.0-GGUF](https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF) | `cohere-transcribe-2-q8_0.gguf` |

Redux is for checkpoint comparison. Its reconstructed weights use the ordinary Parakeet backend without packed ternary acceleration or Moondream's VAD head. Photon's 178 MB footprint, CPU performance, and pause-based segmentation apply to its original implementation. See [CPU comparisons](dev/quality.md#parakeet-cpu-comparison).

For example, to retain fillers while dictating in Japanese with Cohere Nano, select verbatim mode and turn off cleaning.

```bash
parakit start --model-preset cohere-transcribe-2-nano --language ja \
  --cohere-transcript-mode verbatim --no-cleaning
```

Parakeet v3 follows the provider's `main` revision and stores Q8_0 at the cache root. The other Q8_0 presets use pinned provider commits and [revision-specific cache paths](#other-gguf-builds).

Choose a preset and add `--quantize q6_k`. Cohere downloads Q6_K directly. For other presets, [install the optional quantizer](build.md#install-the-q6_k-quantizer) for the first preparation. Start directly or fetch the same cached artifact in advance.

```bash
parakit fetch --model-preset qwen3-asr-1.7b --quantize q6_k
parakit start --model-preset qwen3-asr-1.7b --quantize q6_k
parakit fetch --model-preset cohere-transcribe-2-nano --quantize q6_k
```

To make this your default model and precision, [edit the config file](configuration.md#validation-and-recovery) and set these keys in the `[daemon]` section.

```toml
[daemon]
model_preset = "qwen3-asr-1.7b"
quantize = "q6_k"
```

Local preparation uses the provider revision's F16 GGUF and prints a notice even in quiet mode. It reuses a user-fetched F16 or downloads its own intermediate. Parakit keeps this intermediate if preparation fails. Once the Q6_K model is ready, Parakit removes its intermediate. If cleanup is blocked, it warns and tries again on the next cache hit. `fetch --force` rebuilds local Q6_K from a fresh intermediate and preserves user-fetched F16 files. A failed conversion leaves the previous Q6_K model in the cache. Cached Q6_K can start offline without the quantizer.

Qwen Q6_K retains a Q8_0-or-higher audio encoder. Parakeet quantizes eligible encoder and decoder matrices to Q6_K. Unsupported tensors keep higher precision. The WAV helper accepts the same precision flag with a preset. To rebuild Q8_0 from an original checkpoint, see [source rebuild](#source-rebuild). `fetch --quantize q6_k` conflicts with `--from-source`, a custom source, `--file`, and `--sha256`.

Moondream's [Ultra](https://huggingface.co/moondream/parakeet-ultra) and [Redux](https://huggingface.co/moondream/parakeet-redux) derive from NVIDIA Parakeet v3 and use [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The cstr repositories above provide the GGUF conversions.

### Source Rebuild

Install the [conversion tools](dev/README.md#source-rebuild), then use `--from-source` to rebuild Q8_0 from an original checkpoint.

```bash
parakit fetch --from-source --keep-f16
parakit fetch --from-source --model-preset parakeet-v3 --keep-f16 --keep-nemo
parakit fetch --from-source --model-preset qwen3-asr-1.7b --checkpoint-dir /path/to/Qwen3-ASR-1.7B
```

The first command rebuilds Cohere Transcribe 2 Nano. For [snapshot-based presets](dev/README.md#source-rebuild), `--checkpoint-dir PATH` uses your original weights, configuration and tokenizer and leaves the directory intact. Parakeet v3 downloads its own checkpoint and rejects `--checkpoint-dir`. Parakeet v2 supports only hosted Q8_0 and locally prepared Q6_K.

Rebuilt Q8_0 models use the same cache path as hosted Q8_0. A cached Q8_0 requires no download or conversion. If only F16 is cached, Parakit quantizes it directly. Use `--force` to ignore both cached artifacts and convert the supplied snapshot or fetch the pinned source again. Conversion publishes the Q8_0 model only after quantization succeeds, so a failed rebuild leaves the previous Q8_0 available.

Pass `--keep-f16` to keep the converted intermediate. For v3, `--keep-nemo` retains the downloaded checkpoint. After success, including on a cache hit, Parakit removes intermediates unless you requested them and warns if cleanup fails. It retains downloaded Hugging Face snapshots under `<model cache>/checkpoints/<preset-id>/<source-commit>/`.

#### Cohere source rebuild

For the 2B model, add `--model-preset cohere-transcribe-2` to the Nano command above. Both sizes require `config.json`, `model.safetensors`, `tokenizer.json`, `processor_config.json` and `generation_config.json` in a supplied snapshot. See [conversion checks](dev/quality.md#checkpoint-conversion-acceptance).

After an interrupted conversion, rerun the same command. A warning about [temporary input](dev/architecture.md#model-preparation) cleanup does not prevent reuse of a cached Q8_0 or F16. If a nonempty `.cohere-input` directory has no `.parakit-staging` marker, Parakit leaves it untouched. If it blocks a rebuild, inspect it and move it aside before retrying.

### Other GGUF Builds

Download a custom GGUF by repository, exact filename, revision, or URL.

```bash
parakit fetch cstr/parakeet-tdt-0.6b-v3-GGUF
parakit fetch cstr/parakeet-tdt-0.6b-v3-GGUF --file parakeet-tdt-0.6b-v3-q4_k.gguf
parakit fetch handy-computer/parakeet-tdt-0.6b-v3-gguf@main
parakit fetch https://example.com/models/parakeet-q8.gguf --sha256 '<64-hex-sha256>'
```

Pass a Hugging Face repo (`owner/repo` or `owner/repo@revision`) or a direct HTTP or HTTPS URL. For a repo, automatic selection ignores `.imatrix.gguf` files and chooses the sole remaining GGUF, or the sole file whose name contains `q8_0` in any case. If several candidates remain, pass the exact name with `--file`. An explicit filename can also select a calibration file.

Supply `--sha256` to check both cached and downloaded files against an expected hash. A cached mismatch triggers a download. A downloaded mismatch leaves the previous file in place. If an HTTP/1 server sends neither a content length nor a chunked response, Parakit requires `--sha256` because an early disconnect looks like a completed download. See [download recovery](#download-progress-and-recovery) for interrupted transfers.

Repo fetches store files under `<cache dir>/hub/<owner>--<repo>--<key>/<file>`. The key separates each repo, revision, and file path. URL fetches use `<cache dir>/url/<url-key>/<file>` and key on the exact source URL. To use a custom download by default, set `daemon.model` to the file path.

For mirrors, authentication, proxies, and TLS interception, see [corporate-network downloads](troubleshooting.md#downloads-behind-a-corporate-proxy).

## Microphone

parakit follows the OS default input device and avoids monitor, loopback, and virtual sources when a better input is available. It prefers mono at the default sample rate and format. Multichannel input is downmixed before resampling. The model receives 16 kHz mono PCM.

Microphone capture and WAV helpers share the same native resampler for input at other sample rates. [Resampling checks](dev/quality.md#qwen-and-moondream-comparisons)

On Linux and macOS, the input stream stays warm with 350 ms of pre-roll. On Windows, the stream pauses while idle. Device probes normally run every five idle seconds, separately from recording controls.

One continuously held recording is force-stopped and handed to the worker after 270 seconds. This bounds a missed hotkey-release event without discarding the captured audio. It follows the usual transcription path and normal completion cue.

When the default input changes while idle, a second probe confirms it before parakit switches and prints the new microphone. Quiet mode suppresses that line. Linux tracks the source behind CPAL's generic `default` device through PulseAudio or PipeWire metadata and ignores failed metadata queries. Successful reopens are spaced by at least ten seconds, and capture can continue on a healthy stream during that interval. After a stream failure, parakit backs off retries without blocking recording controls. New captures report the missing input, and stopping a capture returns audio already recorded. Notifications are limited, and parakit announces recovery after a stable interval.

Bluetooth microphones are allowed, but parakit prints a warning because headset profiles often add latency and reduce speech quality. The warning still goes to stderr in `--quiet` mode.

## Insertion

Parakit initiates transcription when recording stops. Linux selects an [IBus or X11 insertion transport](linux-desktop.md#insertion-selection-and-recovery), and other platforms use their desktop input APIs.

All modes convert CRLF and CR to LF, then drop NUL and other ASCII control characters except tab and LF. A whitespace-only result follows the [skipped outcome](logging.md#insertion-outcomes).

Paste mode controls transcript content and the shortcut used by the clipboard route.

| Mode | What it sends | When to pick it |
| --- | --- | --- |
| `terminal` | Native commit on IBus. Clipboard paste uses `Ctrl+Shift+V` on Linux and Windows, or `Cmd+V` on macOS. | Strips trailing newlines and blocks embedded newlines. Native terminal commits also block tabs because they lack clipboard bracketed-paste semantics. |
| `standard` | Native commit on IBus. Clipboard paste uses `Ctrl+V` on Linux and Windows, or `Cmd+V` on macOS. | GUI applications and multiline text. |
| `direct` | Synthetic typing through the platform keyboard API. Linux uses X11. | When clipboard chords fail to reach the target. Direct typing is slower and less reliable for non-ASCII text. |

See [configuration options](config_reference.toml) for platform defaults.

```bash
parakit start --paste-mode terminal
parakit start --paste-mode standard
parakit start --paste-mode direct
```

### Clipboard Staging And Restore

The clipboard route in `terminal` and `standard` modes stages plain text and sends the paste shortcut. Both give the target and clipboard history tools time to observe the staged text, then restore the previous clipboard contents when the clipboard API can round-trip them. Restore support covers text, HTML with a text alternative, copied file lists, and images exposed as normal platform image data. Browser-private image packages, WebP-only payloads, and other clipboard MIME formats are not restorable through `arboard`; when restore is required, parakit clears the staged transcript instead of leaving sensitive text as the active clipboard.

Successful native IBus delivery and direct typing skip this transaction. `--keep-transcript-clipboard` has no effect on them. Rejected or uncertain native delivery attempts a clipboard-only recovery copy, retaining the transcript regardless of this setting; it never sends another paste or commit.

If the previous clipboard cannot be read or changes while parakit saves it, the daemon stages and pastes the transcript and leaves it active. A clipboard history manager may retain the earlier copy.

Before sending the paste shortcut, Parakit checks the staged text, clipboard state and [target focus](#focus-changes). If the clipboard changed or could not be read, Parakit copies the transcript once more, checks focus again and leaves the transcript on the clipboard after paste. On Windows and macOS, a competing write detected during that second focus check cancels the paste and preserves the newer copy.

Restoration preserves newer copies made after dispatch. The target app can still read a different value if the clipboard changes before it processes the shortcut.

`--keep-transcript-clipboard` keeps the transcript active after successful paste or blocked fallback. On macOS and Linux, parakit waits up to two seconds for held modifiers to release before sending the shortcut. If a modifier stays held, parakit skips the paste and keeps the transcript on the clipboard regardless of the setting. This logs `copied_only`, prints a warning, sends a "Transcript copied" notification, and plays the success tone.

See the restore timing on [Linux](linux-desktop.md#insertion-selection-and-recovery), [Windows](windows-desktop.md#insertion), and [macOS](macos-desktop.md#insertion).

Use [daemon history](#daemon-control) for same-session recovery. Clipboard history managers can retain transcripts after parakit restores the active clipboard. Disable the manager if dictated text must expire with the paste.

### Focus Changes

Parakit captures focus at PTT-down and checks it before insertion. See the platform checks for [Linux IBus and X11](linux-desktop.md#focus-guard), [Windows](windows-desktop.md#insertion), and [macOS](macos-desktop.md#insertion).

## Logging And Sounds

For durable transcript records, [enable JSONL logging](logging.md#enable-logging).

Sound cues mark listening, success, errors, and [model reload](#idle-model-offload). Silent captures, failed reloads or transcriptions, and [alerting insertion outcomes](logging.md#insertion-outcomes) play the two-pulse error cue. Parakit plays the listening cue only while the key is held. It drops cues when the playback queue fills and reports playback errors to stderr.

Use `--no-sounds` to turn off cue tones independently of quiet mode.

```bash
parakit start --no-sounds
```

## Configuration

[Edit and validate the config file](configuration.md#validation-and-recovery). Look up keys and values in the [configuration reference](config_reference.toml).
