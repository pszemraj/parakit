# Troubleshooting

Start with the failing [doctor check](running.md#first-run) or inspect the running daemon's [status](running.md#daemon-control).

## Hotkey Problems

If push-to-talk does nothing or triggers another desktop action, check the `hotkey` result and the shortcut bindings for [Linux](linux-desktop.md#shortcut-conflicts), [macOS](macos-desktop.md#hotkey), or [Windows](windows-desktop.md#hotkey). If capture fails only in a particular session or launcher, check [X11 session access](linux-desktop.md#x11-sessions) or [macOS permissions](macos-desktop.md#permissions).

## IBus Dictation Stops After An Upgrade

If the helper fails to attach or `Ctrl+Space` passes through after an upgrade, follow the [IBus helper installation and reload steps](linux-desktop.md#ibus-setup).

## Qwen Context Has No Effect

Check the active model in `parakit status --verbose` and recent dictations in `parakit history --plain`. Follow the [context shortcut and history requirements](models/qwen3-asr.md#prior-dictation-context) and check shortcut registration on [Windows](windows-desktop.md#hotkey) or [X11](linux-desktop.md#shortcut-conflicts).

## Literal Space Appears

Follow the checks for [passive X11](linux-desktop.md#passive-x11-listen), [focused-field IBus](linux-desktop.md#ibus-setup), or the [evdev proxy](linux-desktop.md#evdev-proxy), depending on the active Linux backend.

## Text Does Not Insert

With the daemon running, start a delayed [`test-paste`](running.md#daemon-control) from a terminal, then focus an empty field in the target app before the delay ends. The request sends input to the focused field.

```bash
sleep 3 && parakit test-paste "hello from parakit"
```

```powershell
Start-Sleep -Seconds 3; parakit test-paste "hello from parakit"
```

1. Inspect the target before retrying. Check the [logged outcome](logging.md#insertion-outcomes) and use [transcript recovery](running.md#clipboard-staging-and-restore) if needed.
2. Compare the configured [paste mode](running.md#insertion) and [focus checks](running.md#focus-changes) with the target. See [how to apply configuration or flag changes](configuration.md#validation-and-recovery).
3. For a diagnostic that uses its own probe, see `parakit doctor --deep` on [Linux](linux-desktop.md#deep-doctor-check), [macOS](macos-desktop.md#doctor---deep), or [Windows](windows-desktop.md#doctor---deep). The check depends on the insertion backend and mode.

## macOS Paste Could Not Be Confirmed

Inspect the target first. If the transcript is missing and the notification says it was copied, press `Cmd+V`. If the notification says the clipboard changed, recover the transcript with `parakit copy-last` when history is enabled.

For recurring warnings in one app, use the [delayed paste test](#text-does-not-insert). If the text lands and [paste confirmation](macos-desktop.md#insertion) keeps timing out, try [direct mode](running.md#insertion).

## Wrong Microphone

If speaking triggers the error tone or `parakit: no speech detected`, check `mic` in `parakit doctor` or `parakit status --verbose`. Select the desired default input in desktop sound settings, macOS System Settings > Sound > Input, or Windows Settings > System > Sound. On PipeWire or PulseAudio, compare the default source with the available inputs.

```bash
pactl get-default-source
pactl list sources
parakit doctor
```

See [microphone switching](running.md#microphone) for Bluetooth and device changes, or [Windows microphone permissions](windows-desktop.md#microphone-permissions) if access was denied.

## Model Reload Fails After Idle

Read `model error` and the model filename in `parakit status --verbose`. Check the [model path or cache](running.md#model-cache) and [device visibility](running.md#device-selection), then press the hotkey to retry. To change the model or device, follow [configuration and recovery](configuration.md#validation-and-recovery). See [idle model offload](running.md#idle-model-offload) and [allocation ownership](dev/memory.md#allocation-ownership) for high memory use after offload.

## Build And Model Issues

For a missing CrispASR path dependency, follow [submodule setup](build.md#install). For missing headers or libraries, check [native dependencies](build.md#native-dependencies). For model paths, cache inspection, or a fresh download, see [model cache](running.md#model-cache).

If `crispasr-quantize` or `crispasr-quantize.exe` is missing, [add the quantizer to your existing install](build.md#install-the-q6_k-quantizer) and retry the failed `fetch` or `start` command.

## Downloads Behind A Corporate Proxy

If `parakit fetch` reports a TLS or connection error, check the operating system's trust store and your proxy settings. For TLS interception, install your organization's CA or configure a certificate file or directory. If Hugging Face is blocked, set the mirror endpoint and supply a token if the mirror requires one. See the [download environment variables](configuration.md#environment-variables) for which requests use these settings.

```bash
export HF_ENDPOINT=https://artifactory.example.com/huggingface
parakit fetch
```

## Windows GPU Builds

Check the bundle's [runtime manifest and loader requirements](../scripts/windows/README.md#runtime-manifest), then [select the runtime device](running.md#device-selection).

## macOS Metal Builds

For Metal startup or library errors, check [Metal verification](macos-desktop.md#metal-verification) and [runtime library paths](build.md#runtime-library-paths).
