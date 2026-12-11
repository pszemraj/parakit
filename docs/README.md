# parakit Docs

## Setup

- [Build and install](build.md), including the [optional Q6_K quantizer](build.md#install-the-q6_k-quantizer)
- [Linux input with X11 or IBus](linux-desktop.md)
- [macOS permissions and paste confirmation](macos-desktop.md)
- [Windows build and bundle scripts](../scripts/windows/README.md) and [desktop setup](windows-desktop.md)

## Daily Use

- [Run the daemon, choose a model, and insert text](running.md)
- [Qwen3-ASR language and context](models/qwen3-asr.md) and [Cohere transcription modes](configuration.md#cohere-transcription)
- [Configuration and environment](configuration.md), [starter config](example.toml), and [TOML reference](config_reference.toml)
- [Cleaning profiles, rules, and word replacements](cleaning-rules.md)
- [Transcription and insertion logs](logging.md)
- [Troubleshooting](troubleshooting.md)

## Development

- [Daemon architecture](dev/architecture.md) and [model memory](dev/memory.md)
- [Quality checks](dev/quality.md) and [native model validation](dev/model-validation.md)
- [Rebuild a model from source](running.md#source-rebuild), [install conversion tools](dev/README.md#source-rebuild) or [update CrispASR](dev/README.md#updating-crispasr)
