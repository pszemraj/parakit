# parakit Docs

## Setup

- [Build and install](build.md), including the [optional Q6_K quantizer](build.md#install-the-q6_k-quantizer)
- [Linux input with X11 or IBus](linux-desktop.md)
- [macOS permissions and paste confirmation](macos-desktop.md)
- [Windows build and bundle scripts](../scripts/windows/README.md) and [desktop setup](windows-desktop.md)

## Daily Use

- [Run the daemon, choose a model, and insert text](running.md)
- [Use Qwen3-ASR with language hints and prior dictation](models/qwen3-asr.md)
- [Configuration and environment](configuration.md), [starter config](example.toml), and [TOML reference](config_reference.toml)
- [Cleaning profiles, rules, and word replacements](cleaning-rules.md)
- [Transcription and insertion logs](logging.md)
- [Troubleshooting](troubleshooting.md)

## Development

- [Daemon architecture](dev/architecture.md) and [model memory](dev/memory.md)
- [Quality checks](dev/quality.md) and [native model validation](dev/model-validation.md)
- [Model conversion and CrispASR maintenance](dev/README.md)
