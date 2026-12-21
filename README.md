<!--
Agent notice: do not edit this README unless the user has explicitly asked for
or approved the exact README.md change you are about to make, literally and
verbatim. If that explicit approval is not present, do not touch this file.
-->

# parakit

> A [daemon](https://en.wikipedia.org/wiki/Daemon_(computing))-style[^1] local push-to-talk dictation **kit** originally built around NVIDIA **Para**keet.

[^1]: Despite the daemon inspo, not everything in the design here tracks standard daemons such as `systemd`, therefore this repo is not using the `d` suffix naming convention to avoid confusion.

Hold `Ctrl+Space`, speak, release, and the transcript is inserted into the focused application.

Transcription runs locally through the vendored [CrispASR](https://github.com/CrispStrobe/CrispASR) runtime. The default is [Cohere Transcribe 2 Nano](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano), pre-quantized to [Q8_0](https://huggingface.co/cstr/cohere-transcribe-2.0-nano-GGUF). Use `parakit start --model-preset parakeet-ultra` for [Moondream Parakeet Ultra](https://huggingface.co/moondream/parakeet-ultra), or see the [other model presets](docs/running.md#model-presets), including Qwen3 ASR.

Transcripts pass through configurable [English cleanup rules](docs/cleaning-rules.md) before insertion.

<p align="center">
  <img src="docs/assets/tui.png" alt="parakit TUI" width="600">
</p>

## Install

Install the native, OS-specific packages needed[^2] as explained in [docs/build.md](docs/build.md).

[^2]: These are mostly for audio streaming, hotkey monitoring, and text insertion.

> [!TIP]
> On Linux and Apple Silicon macOS, the recommended installation is directly from Git.

Select your platform and compute backend:

<details open>
<summary><b>CPU (default)</b> - Linux / Apple Silicon macOS</summary>
<br>

```bash
cargo install --locked --git https://github.com/pszemraj/parakit.git parakit
```

<br>
</details>

<details>
<summary><b>CUDA</b> - Linux / NVIDIA GPUs</summary>
<br>

```bash
cargo install --locked --git https://github.com/pszemraj/parakit.git --features cuda parakit
```

<br>
</details>

<details>
<summary><b>Vulkan</b> - Linux / Vulkan-compatible GPUs</summary>
<br>

```bash
cargo install --locked --git https://github.com/pszemraj/parakit.git --features vulkan parakit
```

<br>
</details>

<details>
<summary><b>Metal</b> - Apple Silicon macOS</summary>
<br>

The recommended path for M1 and later Apple Silicon is to install via the `metal` feature:

```bash
cargo install --locked --git https://github.com/pszemraj/parakit.git --features metal parakit
```

<br>
</details>

<details>
<summary><b>Windows</b> - CPU / CUDA / Vulkan</summary>
<br>

Windows needs some extra build setup, so it uses a helper script instead of `cargo install`:

```powershell
git clone --recurse-submodules https://github.com/pszemraj/parakit.git
cd parakit
# Use --backend vulkan or --backend cuda for hardware acceleration.
.\scripts\windows\build.ps1 --backend cpu
```

Use `--backend cuda` or `--backend vulkan` for GPU builds. The script configures the native build tools and packages an app directory with optional runtime DLLs. See the [Windows installation guide](scripts/windows/README.md) for prerequisites and more options.

</details>

### From a local checkout

On Linux and Apple Silicon macOS, to install from a local checkout instead:

```bash
git clone --recurse-submodules https://github.com/pszemraj/parakit.git
cd parakit
cargo install --locked --path .
```

Bundled builds link CrispASR/ggml statically.[^3]

[^3]: Native OS and accelerator runtime prerequisites still apply. See [install behavior](docs/build.md#install).

## First Run

The default model (~504 MB) downloads automatically when needed. Dictation works offline afterward.

Run the `doctor` subcommand to preflight check, and start up[^4] the daemon:

[^4]: `parakit` with no subcommand is equivalent to `parakit start`. Run `parakit start --help` for options.

```bash
parakit doctor && parakit
```

If `doctor` finds issues with the setup/build, it will exit 1 and print details on what's wrong. Otherwise, the following `parakit` command starts up the daemon. try it:

1. Switch to another app or text field, and put the cursor where you want text inserted.
2. Press and hold `Ctrl+Space`, say something, then release.
   - Sounds indicate start, stop, or error states.
3. Watch the dictated text appear at your cursor.

For background mode, paste options, and other runtime-related options see [docs/running.md](docs/running.md).

Linux uses X11 hotkeys and clipboard paste by default on X11, and IBus on GNOME Wayland. Native insertion on X11 requires `--hotkey-backend ibus`; Wayland push-to-talk requires a focused editable field with the Parakit input source selected. See [docs/linux-desktop.md](docs/linux-desktop.md).

## Docs

Full index: [docs/README.md](docs/README.md)

- Build and native dependencies: [docs/build.md](docs/build.md)
- Running, control socket, model cache, logging, and paste modes: [docs/running.md](docs/running.md)
- Config file, precedence, and user rules: [docs/configuration.md](docs/configuration.md)
- Troubleshooting: [docs/troubleshooting.md](docs/troubleshooting.md)

## License

Project code is MIT. See [LICENSE](LICENSE). Downloaded model files keep their upstream licenses; Parakeet Ultra weights are CC-BY-4.0.
