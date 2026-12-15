# Troubleshooting

Use [doctor](running.md#first-run) before startup. If your daemon is already running, use its [status](running.md#daemon-control). An active daemon can hold both the startup lock and the dictation shortcut.

## Hotkey Problems

If push-to-talk does nothing or triggers another desktop action, check the `hotkey` result and the shortcut bindings for [Linux](linux-desktop.md#shortcut-conflicts), [macOS](macos-desktop.md#hotkey), or [Windows](windows-desktop.md#hotkey). If capture fails only in a particular session or launcher, check [X11 session access](linux-desktop.md#x11-sessions) or [macOS permissions](macos-desktop.md#permissions).

With models that lack prior-dictation context, the [extra shortcut](models/qwen3-asr.md#prior-dictation-context) is off by default. Set `hotkey.context_fallback = true` in your config and run `parakit restart` to use it for ordinary dictation.

## IBus Dictation Stops After An Upgrade

If the helper fails to attach or `Ctrl+Space` passes through after an upgrade, follow the [IBus helper installation and reload steps](linux-desktop.md#ibus-setup).

## Qwen Context Has No Effect

Check the [context shortcut and history requirements](models/qwen3-asr.md#prior-dictation-context) and look for a shortcut conflict on [Windows](windows-desktop.md#hotkey) or [X11](linux-desktop.md#shortcut-conflicts).

Also check the launch environment. If [`CRISPASR_QWEN3_HOTWORDS_AS_CONTEXT`](configuration.md#crispasr_qwen3_hotwords_as_context) is set to `0`, Parakit transcribes without prior context even though the context shortcut still records an ordinary dictation.

## Literal Space Appears

Follow the checks for [passive X11](linux-desktop.md#passive-x11-listen), [focused-field IBus](linux-desktop.md#ibus-setup), or the [evdev proxy](linux-desktop.md#evdev-proxy), depending on the active Linux backend.

## Text Does Not Insert

Run the [delayed paste test](running.md#daemon-control) in a disposable field and inspect the field before retrying. Compare the [insertion outcome](logging.md#insertion-outcomes) with the expected [paste mode](running.md#insertion).

For a diagnostic with its own probe, see `parakit doctor --deep` on [Linux](linux-desktop.md#deep-doctor-check), [macOS](macos-desktop.md#doctor---deep), or [Windows](windows-desktop.md#doctor---deep).

## macOS Paste Could Not Be Confirmed

Inspect the target first. If the transcript is missing and the notification says it was copied, press `Cmd+V`. If the notification says the clipboard changed, recover the transcript with `parakit copy-last` when history is enabled.

For recurring warnings in one app, use the [delayed paste test](running.md#daemon-control). If the text lands and [paste confirmation](macos-desktop.md#insertion) keeps timing out, try [direct mode](running.md#insertion).

## Wrong Microphone

If speaking triggers the error tone or `parakit: no speech detected`, check `mic` in `parakit doctor` or `parakit status --verbose`. Select the desired default input in desktop sound settings, macOS System Settings > Sound > Input, or Windows Settings > System > Sound. On PipeWire or PulseAudio, compare the default source with the available inputs.

```bash
pactl get-default-source
pactl list sources
parakit doctor
```

See [microphone switching](running.md#microphone) for Bluetooth and device changes, or the microphone permissions for [macOS](macos-desktop.md#permissions) or [Windows](windows-desktop.md#microphone-permissions) if access was denied.

## Model Reload Fails After Idle

Read `model error` and the model filename in `parakit status --verbose`. Check the [model cache](running.md#model-cache) and [device visibility](running.md#device-selection), then [retry model loading](running.md#idle-model-offload). See [allocation ownership](dev/memory.md#allocation-ownership) if memory stays high after offload.

## Build And Model Issues

For a missing CrispASR path dependency, follow [submodule setup](build.md#install). For missing headers or libraries, check [native dependencies](build.md#native-dependencies). For model paths, cache inspection, or a fresh download, see [model cache](running.md#model-cache).

If `crispasr-quantize` or `crispasr-quantize.exe` is missing, [add the quantizer to your existing install](build.md#install-the-q6_k-quantizer) and retry the failed `fetch` or `start` command.

## Downloads Behind A Corporate Proxy

If `parakit fetch` reports a TLS or connection error, check [proxy and certificate settings](configuration.md#https_proxy-http_proxy-all_proxy-no_proxy). If the Hugging Face host is blocked, set the [mirror endpoint](configuration.md#hf_endpoint) and provide a token if that mirror requires one.

```bash
export HF_ENDPOINT=https://artifactory.example.com/huggingface
parakit fetch
```

## Windows GPU Builds

Check the bundle's [runtime manifest and loader requirements](../scripts/windows/README.md#runtime-manifest), then [select the runtime device](running.md#device-selection).

## macOS Metal Builds

For Metal startup or library errors, check [Metal verification](macos-desktop.md#metal-verification) and [runtime library paths](build.md#runtime-library-paths).
