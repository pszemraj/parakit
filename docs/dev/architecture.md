# Architecture

## Thread Model

```text
main thread                  CLI, setup, and blocking hotkey backend
recording coordinator thread hotkey transition -> focus snapshot -> audio start/stop -> PCM handoff
audio manager thread         owns the current cpal::Stream and follows the default mic
microphone probe thread      queries the selected input without blocking recording controls
cpal callback thread         mixes input to mono and pushes frames into a bounded SPSC ring
audio drain thread           drains ring -> resamples -> updates pre-roll and active recording
worker thread                owns optional Engine, reload/offload, transcribe -> clean -> insert
optional sound thread        opens rodio output only while playing cue tones
notification thread          delivers desktop notifications from a bounded queue
IPC listener thread          accepts local control connections
IPC client threads           handle local control commands
Linux IBus client thread     watches the helper and sends guarded native commits through GDBus
Windows clipboard thread     observes clipboard-history acknowledgement when available
```

On Linux, IBus manages `parakit-ibus` separately from the daemon. Its GLib event loop owns the factory, `IBusEngineSimple` instances, target generations, and commit callbacks. The executable links only the input-method bridge and its system libraries.

## State Machine

```text
Idle
  PTT down
Recording
  PTT up or maximum utterance duration
Transcribing
  native submission, paste, optional clipboard fallback, block, or skip
Idle
```

The worker skips empty and effectively silent captures before inference. The `Engine` right-pads short audio and uses ordinary transcription below one second, including calls that request Qwen context.

The stopped-PCM event carries the [shortcut mode](../running.md#context-shortcut) selected at key-down. If the backend supports [prior dictation context](../models/qwen3-asr.md#prior-dictation-context), the worker reads history when either the shortcut or `qwen.context_on_default_hotkey` requests it. The [logged mode](../logging.md#transcription-record-fields) still identifies the shortcut pressed.

The worker owns [model residency](../running.md#idle-model-offload). A shared activity gate admits recording before audio starts, and its lease follows PCM through queued transcription and insertion. IPC insertion takes the same gate before waiting for the insertion mutex. Expiry removes the session from the worker slot under the gate. The worker drops the session after unlocking and finishes teardown before reloading. Both operations leave the gate unlocked for capture. Status and history reads take no lease.

Startup resolves the model path and inference options into an `EngineRecipe`. Reload reuses the recipe and checks device availability again. During non-verbose startup, model opening temporarily suppresses process-wide stderr. During non-verbose reload, the filter recognizes complete informational loader lines from Parakeet, Qwen, and Cohere. Warnings, errors, and unrelated output pass through. See the [engine recipe](../../src/daemon/engine_runtime.rs) and [loader filter](../../src/daemon/stderr.rs).

IPC stop wakes the worker and waits for its engine to be destroyed before running native process teardown. The lifetime guard is registered before IPC startup and transferred with the engine. Stop shares a bounded budget with insertion completion, without holding the insertion mutex while waiting for the worker. If the budget expires, immediate process termination avoids racing C++ static destructors with live native buffers. A failed hotkey backend returns to the daemon owner, which uses the same handshake before exiting with status 2.

The main thread saves the launch environment before setting native runtime defaults. On restart, the replacement sends the original daemon its preflight result through a private pipe. It keeps the checked configuration while waiting for the singleton lock. One mutex serializes stop and restart decisions with startup quantization. The quantization guard covers the external process and cache publication. It rejects restart while held, and an accepted shutdown prevents startup from acquiring it. [Daemon control](../running.md#daemon-control)

Recording uses a session epoch to keep queued samples from a finished utterance out of the next one. See [microphone behavior](../running.md#microphone).

## Ownership Constraints

- `cpal::Stream` is not reliably `Send`, so the live stream stays on the audio manager thread.
- `rodio::OutputStream` is not reliably `Send`, so cue playback lives on its own thread.
- Parakit's `OwnedSession` is `Send` but not `Sync`, so the worker owns `Engine` directly. Do not wrap it in `Arc<Engine>`.
- Hotkey backends emit only logical press/release transitions. They do not call audio, ASR, clipboard, or insertion code.

Startup and WAV simulation share resolved settings through `WorkerSettings`. `WorkerCtx` supplies the resources specific to each mode. Simulation uses a silent notifier, disabled sounds and insertion, and a private in-memory history. Startup exposes IPC before cleaner and model initialization. The banner reads the same `DaemonInfo` as IPC status. Optional `parakit_version` and `cleaner_version` fields on the IPC status response allow a new client to read older daemon responses. [Worker simulation](quality.md#ptt-worker-simulation)

The daemon and `transcribe-file` apply the [native inference defaults](../configuration.md#native-inference-controls) before creating threads or opening a model.

The Linux daemon attaches to the helper over IBus's private bus and advertises recording readiness. Input callbacks emit directed PTT signals without waiting for daemon work. At the actual PTT press, the engine captures a token containing helper/attachment lifetime, engine identity, and focus generation. The coordinator carries it unchanged through capture and inference. Validation and `commit_text` run together on the helper's owning loop. See [focus changes](../running.md#focus-changes) for delivery policy.

## Cleaner Rules

Add a built-in at the intended position in [`DEFAULT_RULES`](../../src/rules/defaults.rs). Use `regex_rule!` for ordinary substitutions, `fancy_rule!` for bounded advanced matching such as backreferences, and `procedural_rule!` for token or syntax rules. [Cleaning failure fields](../logging.md#transcription-record-fields)

Give each rule a stable name, activation, regression coverage, and per-rule hit attribution. Choose an activation using the [cleanup profiles](../cleaning-rules.md#profiles). Keep the five `RuleKind::Numbers` entries adjacent so the engine can process enabled numeric categories in one scan. Increment `CLEANER_VERSION` when behavior, identity, or order changes. Check downstream matches with a corpus replay before moving a pass. [Rule order](../cleaning-rules.md#rule-order) and [corpus replay](quality.md#cleaning-corpus-replay)

`build_cleaner`, `build_enabled_cleaner`, and `validate_configured_rules` share input validation.

## Model Preparation

The fetch dispatcher selects hosted download, local quantization, or checkpoint conversion. Each rebuild locks its destination before inspecting or publishing the artifacts. For Cohere checkpoints whose alignment-head settings use the shorter keys, conversion writes a private config with the converter's expected keys and stages references or copies of the weight and tokenizer files. A retry clears an interrupted staging directory owned by Parakit for that destination while holding the same lock. The original checkpoint stays intact. See the [checkpoint converter](../../src/fetch/source.rs) and [source rebuild commands](../running.md#cohere-source-rebuild).

## Module Map

| Path | Responsibility |
| --- | --- |
| `src/{main,cli,app}.rs` | Binary entrypoint, CLI definitions and precedence merge, and command dispatch. |
| `src/output.rs` | Command output on stdout that ends quietly when its reader closes the pipe. |
| `src/config.rs` | `config.toml` path resolution, parsing, validation, and template. |
| `src/daemon/desktop/hotkey.rs`, `src/daemon/desktop/hotkey/{linux,macos}.rs` | Hotkey backends and hotkey state helpers. |
| `src/daemon/hotkey_help.rs` | Shared user-facing hotkey remediation text. |
| `src/daemon/recording.rs` | Hotkey transition coordinator, focus snapshot, audio start/stop, and PCM handoff. |
| `src/daemon/audio/capture.rs`, `src/daemon/audio/capture_{device,drain,monitor,stream}.rs` | Capture handle and pre-roll, microphone selection, ring-buffer drain and resampling, background device probes and change confirmation, and live stream ownership and restart. |
| `src/daemon/audio/pactl.rs` | Linux `pactl` queries for default-source identity polling and startup/reopen microphone display details. |
| `src/daemon/worker.rs` | Worker events, model lifecycle, ASR, cleanup, and completion. |
| `src/daemon/worker/insertion.rs` | Paste sanitizer, focus guard, clipboard fallback, and insertion reporting. |
| `src/daemon/{model_lifecycle,engine_runtime}.rs` | Activity admission, session residency, and the shared open/warmup recipe. |
| `src/daemon/worker_shutdown.rs` | Worker lifetime and bounded IPC shutdown handshake. |
| `src/app/start.rs` | Daemon startup, replacement preflight and worker setup. |
| `src/app/simulation.rs` | Acknowledged WAV dictations and configured idle/reload validation. |
| `src/app/config_command.rs` | `parakit config` subcommands: show, path, init, and edit. |
| `src/app/cache_command.rs` | `parakit cache` listing and directory commands. |
| `src/ibus_command.rs`, `src/bin/parakit_ibus.rs` | Linux IBus registration, removal, read-only setup status, and the standalone engine executable. |
| `src/daemon/desktop/ibus/` | Native IBus engine/factory, daemon GDBus client, target lifetimes, and submission evidence. |
| `src/daemon/desktop/linux_insertion.rs` | Linux insertion-backend selection and recording target capture independent of clipboard paste mode. |
| `src/daemon/ipc.rs`, `src/daemon/ipc/{client,restart,unix_socket,windows_pipe}.rs` | Local control protocol, transcript ring buffer, restart coordination, control client, and platform transports. |
| `src/daemon/ipc/{history,history_picker}.rs` | Prior-context selection, full-text lookup/copy by daemon-session and entry reference, and the terminal picker. |
| `src/daemon/desktop/windows_{clipboard_history,focus,input,security}.rs` | Windows clipboard-history acknowledgement, foreground checks, `SendInput` helpers, and privilege diagnostics. |
| `src/daemon/instance.rs` | Singleton lock, runtime directory and control socket path. |
| `src/daemon/{preflight,preflight_ibus}.rs`, `src/daemon/desktop/{session,wsl}.rs` | Startup checks and desktop session discovery. |
| `src/daemon/audio/{alsa.rs,alsa_silence.c}`, `src/daemon/desktop/x11.rs`, `src/daemon/macos/` | ALSA diagnostics, X11 helpers, and macOS permission, focus, input, and deep diagnostics. |
| `src/daemon/{logging,notifications,sounds}.rs` | Runtime logging, desktop notifications, and generated audio cues. |
| `src/daemon/{stderr,subprocess}.rs` | Native stderr suppression and the reload loader-line filter, and bounded waits for desktop helper commands. |
| `src/fetch/` | Preset Q8_0 downloads, hosted and locally prepared Q6_K, Hugging Face repo and direct-URL sources, source rebuilds, and explicit `--sha256` checks. |
| `src/models/{family,preset,cache}.rs` | Backend families and their capabilities, presets with provider revisions, model selection and quantization choices, and the model cache directory. |
| `src/models/{args,language,cohere}.rs` | Shared daemon and WAV model arguments, language hints, and Cohere transcript styles. |
| `src/models/gguf.rs` | GGUF type labels for startup, cache listings, the WAV helper and transcription logs. |
| `src/paths.rs` | XDG base-directory and explicit path-override helpers shared by config, cache, and daemon runtime paths. |
| `src/build_info.rs` | Build-time CrispASR and ggml diagnostics. |
| `src/inference/gpu.rs`, `build/native/ggml_device_shim.cpp` | Bundled ggml device listing through the C++ device shim. |
| `src/inference/warmup.rs` | Qwen speech readiness and synthetic probes for other families. |
| `src/inference/{mod,engine}.rs` | Model backend detection, [CrispASR](https://github.com/CrispStrobe/CrispASR) session ownership, public re-exports and the shared `TARGET_RATE` sample-rate constant. |
| `src/inference/context.rs` | Scoped Qwen context with its retry fallback, and short-audio padding. See the [Qwen comparison guide](quality.md#qwen-and-moondream-comparisons) for windowed audio attention. |
| `src/inference/{options,runtime}.rs` | Per-family native controls with readiness option restoration, and startup defaults (explicit overrides retained), device modes, and thread counts. |
| `src/inference/session.rs` | Raw-ABI CPU/GPU session opening and the local FFI helpers. |
| `src/{lib,checksum,test_support}.rs` | Library crate root, digest helpers, and unit-test fixtures. |
| `src/rules/{engine,defaults,passes,user}.rs` | Transcript cleanup pipeline, profiles, built-in rule table, procedural passes, and user rules from `config.toml`. |
| `src/rules/{numbers,number_guards,number_labels,number_quantities,number_versions,number_words}.rs` | Shared numeric tokenization and rendering, quantity extents and connected bounds, protected quantities, calendar years, versions, and number-word/unit vocabulary. |
| `src/rules/stutters.rs` | Adjacent repeated-word collapsing and configured repetition exceptions. |
| `src/rules/phrase_breaks.rs` | Filled pauses and function-word punctuation repair. |
| `src/daemon/desktop/{inject,clipboard_restore}.rs`, `src/daemon/desktop/inject/` | Insertion contract and injector, focus snapshots, clipboard backend and snapshots, the guarded paste transaction and change detection, X11/XTest paste chord, guarded direct insertion, restore timing, and desktop insertion probes. |
| `src/data_log.rs` | JSONL transcription and insertion-outcome logging. |
| `src/audio_file.rs` | WAV decoding and mono mixing; shared Rubato target-rate resampler used by file input and live capture on every platform. See [microphone behavior](../running.md#microphone). |
| `examples/transcribe_file.rs` | Raw file-based inference smoke and quality checks. |
| `examples/audit_cleaning.rs` | Built-in cleaner replay over historical JSONL logs. |
| `scripts/transcribe_nemo_parakeet.py` | NeMo reference transcription helper. |
| `build.rs`, `build/{native_link,static_link}.rs` | Shared CMake settings for inference and the quantizer, accelerator selection, archive and runtime linkage, and device-shim compilation. |
| `build/blas.rs`, `build/{openblas_roots,unix_openblas,windows_openblas}.rs` | [BLAS provider selection](../build.md#blas-and-mkl), prefix search order, platform-specific layout checks and selection of Windows runtime DLLs. |
| `build/ibus.rs` | Linux IBus C bridge compilation and target-specific system linkage. |
| `src/bin/crispasr_quantize.rs`, `build/quantizer.rs`, `build/native/quantizer_windows.cpp` | [Optional quantizer build](../build.md#crispasr-and-backends) and Windows UTF-8 argument and path handling. |
| `build/native_correctness.{rs,cmake}`, `build/native/qwen_correctness.hpp` | [Bundled native corrections](../build.md#crispasr-and-backends) compiled from generated sources. |
| `build/windows_{artifacts,cuda,manifest,runtime}.rs`, `scripts/windows/{build,common,toolchains,install}.ps1` | Windows toolchain discovery, DLL discovery and cleanup, runtime-manifest generation, bundle assembly, and per-user installation. |

## Failure Policy

Any failed required startup or preflight step stops the process. This includes config and cleaner validation, session and singleton checks, insertion and local IPC setup, and opening the model, microphone, or hotkey backend.

The daemon reports runtime failures and continues when possible. See [insertion outcomes](../logging.md#insertion-outcomes) for delivery and uncertainty.

`ClipboardSnapshot` in [`clipboard_store.rs`](../../src/daemon/desktop/inject/clipboard_store.rs) owns capture, restoration, and exact payload comparison. Production restoration consumes the saved value and checks ownership through `StagedClipboard`. Diagnostic restoration borrows the snapshot for cleanup retries. [macOS deep diagnostics](../macos-desktop.md#doctor---deep)

`PasteReport` describes transaction results and acknowledgement telemetry. `InsertReport` adds worker policy, direct-typing progress, and degraded-outcome diagnostics. Staging uses one `From<StageOutcome>` conversion into paste telemetry; the worker retains separate notifications, history, and alert decisions. The serialized fields and outcome meanings are in [logging](../logging.md#insertion-record-fields).
