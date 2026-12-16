# Configuration

Save this TOML at the path printed by `parakit config path` to keep sentence-final periods and leave ordinary numbers below five spelled out.

```toml
[cleaning]
keep_trailing_period = true
number_threshold = 5
```

Download the [starter config](example.toml) or browse the [available TOML settings](config_reference.toml) and [environment variables](#environment-variables). To fix a word parakit often transcribes incorrectly, see [word replacements](cleaning-rules.md#word-replacements).

## File Location

Parakit resolves the config path in this order.

1. `PARAKIT_CONFIG_PATH` when set to a nonempty value, used verbatim on every platform.
2. Linux and macOS: `$XDG_CONFIG_HOME/parakit/config.toml`, or `$HOME/.config/parakit/config.toml` when `XDG_CONFIG_HOME` is unset or empty.
3. Windows: `%APPDATA%\parakit\config.toml`.

An absent file at the default location uses the built-in defaults. An empty `PARAKIT_CONFIG_PATH` prevents path resolution. When it names a missing file, commands that load the config fail until you create the file or unset the override. Use `parakit config init` to create it. The path conventions in the [config reference](config_reference.toml) also apply to this override.

## Commands

| Command | Result |
| --- | --- |
| `parakit config path` | Print the selected path without reading the file. |
| `parakit config init` | Create the parent directories and a template. Pass `--force` to overwrite an existing file. |
| `parakit config show` | Validate the file and display resolved values. Bare `parakit config` does the same. |
| `parakit config edit` | Open the file with the [configured editor](#editor-selection), creating the template first if needed. |

`config show` prints a summary of file settings merged with built-in defaults. Use `parakit status --verbose` to inspect the [running daemon's settings](running.md#daemon-control). On Linux, the config summary lists the configured [insertion and hotkey backends](linux-desktop.md#insertion-selection-and-recovery). With `daemon.model` set, it reports the preset as inapplicable and precision as `(from model file)`.

`config show` warns when explicitly configured settings do not apply to the selected model. For example, the [full reference](config_reference.toml) sets Qwen options that are inactive with the default Cohere Nano preset. The [starter config](example.toml) omits those options.

For a preset, `config show` checks the settings without downloading weights. For `daemon.model`, it inspects the local GGUF. If it cannot identify the backend, it warns and skips the model-specific check. A valid config can therefore pass even if the model file is missing.

Use `parakit config show --quiet` to validate without stdout and keep warnings on stderr. The flag also suppresses normal stdout from `config path` and `config init`.

### Editor Selection

`config edit` uses `$VISUAL`, falling back to `$EDITOR` when `VISUAL` is unset, empty, or whitespace-only. The value is split into an executable plus arguments using shell-style quoting, then launched directly with the config path appended. `EDITOR="code -w"` therefore works without invoking a shell. If both variables are blank or unset, the command prints the path to edit by hand and exits with an error.

## Precedence and Loading

See the [config reference](config_reference.toml) for precedence, validation errors, and the CLI overrides for each key. Empty CLI paths (`-m ""` and `--log-dir ""`) fail during argument parsing.

## Source Language

Set `language` under `[daemon]` to a supported code or its English name. Use `--language` on startup to override that setting for one launch. `auto` is the default and can override a saved hint.

```toml
[daemon]
language = "en"
```

Qwen and Cohere accept language hints. See the [config reference](config_reference.toml) for each model family's languages. If a recognized hint is unavailable for the selected model, Parakit warns and starts with that model's default language behavior. An unknown language fails validation.

If you previously set `language` under `[qwen]` or `[cohere]`, move it to `[daemon]`. Choose one shared value if you had both settings. Use `auto` if your old Cohere hint was an empty string. Replace `--qwen-language` and `--cohere-language` in launch commands with `--language`.

## Cohere Transcription

Select a [Cohere model preset](running.md#model-presets) or pass a Cohere GGUF as the local model. Set `transcript_mode` in `[cohere]` and see [source language](#source-language) to set a language hint. Parakit validates the mode whenever it loads the config and applies it to Cohere sessions.

Cohere defaults to native `clean` mode. Set `verbatim` to ask the model to retain spoken fillers and repetitions.

```toml
[cohere]
transcript_mode = "verbatim"
```

Cohere uses the audio and language hint without prior dictations. Parakit disables native word timestamps for dictation. Parakit applies text rules after either mode. [Disable cleaning](cleaning-rules.md#language) to prevent those rules from changing verbatim output. The selected [paste mode](running.md#insertion) controls insertion and newline handling.

With the [bundled backend](build.md#crispasr-and-backends), if any audio chunk reaches its decoding limit before the end-of-sequence token, the whole dictation fails. No partial text is inserted or added to history.

## Preserving Repeated Words

Set [repetition exceptions](cleaning-rules.md#casual-forms-and-stutters) for deliberate repeats.

## Validation and Recovery

Run `parakit config edit`, then `parakit config show` to check the file. Preview any changes to [cleaning rules](cleaning-rules.md#inspect-and-test).

The daemon reads the file at startup. After a successful `config show`, apply edits with [`parakit restart`](running.md#daemon-control). The replacement daemon checks the updated file with the original launch arguments before it takes over. See [setting precedence](config_reference.toml) and [startup diagnostics](running.md#first-run).

`config show`, `doctor`, `rules`, and `start` (including PTT simulation) load the file. You can repair an invalid file with `config edit` and stop a running daemon with `parakit stop`. `fetch`, `cache`, Linux `ibus` commands, and control commands other than `restart` work independently of the file contents.

## Environment Variables

Set these variables in the launching environment. If you store them in an environment file such as `.env`, load it before starting parakit. See [building](build.md) for build-time settings.

### `PARAKIT_CONFIG_PATH`

Config-file override. See [path selection and missing-file behavior](#file-location).

### `PARAKIT_MODELS_DIR`

See [model cache paths](running.md#model-cache).

### `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `HOME`

On Linux and macOS, `XDG_CONFIG_HOME` selects the [config base](#file-location). `XDG_CACHE_HOME` selects the base for the [model cache](running.md#model-cache) and the runtime fallback below. Relative values are used as given. If the relevant XDG variable is empty or unset, parakit uses `HOME` and reports `HOME is unset or empty` when that is unavailable.

### `XDG_RUNTIME_DIR`

On Linux, `$XDG_RUNTIME_DIR/parakit` holds `parakit.lock` and `control.sock`. If the variable is unset or empty, parakit uses `$XDG_CACHE_HOME/parakit/run` or `$HOME/.cache/parakit/run`. macOS uses the cache fallback. Windows keeps the lock in `parakit\run` inside Local AppData and uses a named pipe for control.

On Unix, the socket directory must belong to you. Parakit sets its mode to 0700. A `path must be shorter than SUN_LEN` error means the full socket pathname is too long. Use a shorter runtime directory on Linux or a shorter cache root on macOS. Start the daemon and run [control commands](running.md#daemon-control) with the same path settings.

### `VISUAL`

See [editor selection](#editor-selection).

### `EDITOR`

See the [editor fallback](#editor-selection).

### `DISPLAY`

Linux. Required by X11 hotkeys, clipboard paste, direct typing, and the existing clipboard-copy backend. Native IBus insertion and focused-field PTT do not require it.
Inherit it from the desktop session. An XWayland DISPLAY never enables XTest insertion into native Wayland applications.

### `XDG_SESSION_TYPE`

Linux. A case-insensitive `wayland` selects Wayland session handling. Any other set value, including an empty string, skips the `WAYLAND_DISPLAY` fallback. See [Linux desktop input](linux-desktop.md).

### `WAYLAND_DISPLAY`

Linux. Consulted only when XDG_SESSION_TYPE is absent. A nonempty value is then treated as a Wayland session.

### `XAUTHORITY`

Linux. Only reported by `parakit doctor --verbose` and by startup failure messages. parakit makes no decision from it. The X11 libraries read it themselves.

### `USER`

Linux. Only fills in the user name in the permission fix shown for the evdev-proxy-experimental backend. It has no other effect.

### `OMP_NUM_THREADS`, `OPENBLAS_NUM_THREADS`, `OMP_WAIT_POLICY`

On Windows, opening a model defaults `OMP_NUM_THREADS` to the resolved inference thread count, `OPENBLAS_NUM_THREADS` to `1`, and `OMP_WAIT_POLICY` to `PASSIVE`. Existing values, including empty strings, are preserved. The defaults remain in the process environment for later opens. They are set when the model opens, after the native libraries load, so a runtime that reads its settings at load time or through the C runtime may not see them; setting them in the launch environment is the way to be certain.

### Native Inference Controls

These controls have no TOML keys or CLI flags. Parakit preserves existing values, including empty strings. See [daemon control](running.md#daemon-control) to change the launch environment.

`parakit` and the `transcribe-file` example default `CRISPASR_FC_PW_Q8` and `CRISPASR_FC_FUSED_QKV` to `0` at process start. The native library caches these two controls after the first read.

#### `CRISPASR_FC_PW_Q8`

Controls whether native model loading repacks the F16 convolution pointwise weights of each layer into an extra Q8_0 copy.
The library treats a value starting with 0 as off, any other nonempty value as on, and an empty or absent value as automatic, which repacks only a model that is already quantized.

#### `CRISPASR_FC_FUSED_QKV`

Controls whether native model loading concatenates each layer's attention query, key, and value weights into an extra fused copy.
The library treats a value starting with 0 as off, and any other value, including an empty string or an absent variable, as on.

#### `CRISP_AUDIO_WINDOWED_ATTN`

Parakit defaults this Qwen audio-encoder control to `1` before initialization. A nonzero integer enables windowed attention. Zero, an empty value, or a nonnumeric value selects the dense path for Qwen models without explicit windowed-attention metadata. Models with that metadata retain their own behavior. See [reference comparison settings](dev/quality.md#qwen-and-moondream-comparisons).

#### `CRISPASR_QWEN3_HOTWORDS_AS_CONTEXT`

Defaults to `1` at startup so Qwen session hotwords carry free-form context.
A nonzero integer enables raw context. Zero, empty, or nonnumeric values make Parakit transcribe without prior context.

#### `CRISPASR_QWEN3ASR_QUANT_AUDIO`

Native Qwen quantizer override. A nonempty value not starting with 0 allows audio-encoder tensors to use the target quantization below the normal Q8_0 floor.
`parakit fetch --from-source` and Q6_K preparation (`fetch` or automatic startup) set it to 0 for the quantizer child process, preserving the native audio-encoder precision policy regardless of the launching environment. It does not change the parent environment or runtime inference.

### `CUDA_VISIBLE_DEVICES`

The CUDA runtime accepts a comma-separated list of NVIDIA GPU indices or UUIDs. An empty value hides all CUDA devices. Each visibility variable affects only its own backend. See [device selection](running.md#device-selection) for how parakit uses visible devices.

### `GGML_VK_VISIBLE_DEVICES`

The Vulkan backend accepts a comma-separated list of physical-device indices in the GPU0, GPU1 order of `vulkaninfo --summary`. An empty value hides all Vulkan devices. An invalid index disables the Vulkan backend. The Vulkan0, Vulkan1 names in `parakit doctor --verbose` number only the visible devices, so they can differ from driver indices.

### `HF_ENDPOINT`

Base URL that replaces https://huggingface.co for default/preset model downloads, `parakit fetch <repo>`, and `parakit fetch --from-source`. This includes automatic startup downloads.
A blank value means the default. Parakit trims trailing slashes. Direct URL fetches use the URL supplied on the command line.

### `HF_TOKEN`

Bearer token sent to the Hugging Face endpoint (HF_ENDPOINT or the default) for those downloads. Blank means none. It is never sent for a direct URL fetch.

### `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`

Read by the HTTP client library (reqwest's system-proxy support), in upper and lower case, for model downloads. They affect `fetch` and the automatic download only.

### `SSL_CERT_FILE`, `SSL_CERT_DIR`

`SSL_CERT_FILE` names a PEM certificate bundle. `SSL_CERT_DIR` names certificate directories separated by `:` on Unix or `;` on Windows. When either is set, the TLS library loads roots only from those locations instead of the operating system trust store. Without them, it uses the native store. See [rustls-native-certs](https://docs.rs/rustls-native-certs/0.8.3/rustls_native_certs/fn.load_native_certs.html).

### `PATH`

See [source rebuild tools](dev/README.md#source-rebuild), [quantizer lookup](build.md#install-the-q6_k-quantizer), and [editor selection](#editor-selection).
