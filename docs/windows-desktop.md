# Windows Desktop Setup

## Build

Use a native Windows terminal to launch the daemon. See [Windows installation](../scripts/windows/README.md) and [first run](running.md#first-run).

## Microphone Permissions

In Windows 11, open Settings > Privacy & security > Microphone and enable microphone access for desktop apps. On Windows 10, use Settings > Privacy > Microphone. See [Microsoft's permission instructions](https://support.microsoft.com/en-us/windows/privacy/turn-on-app-permissions-for-your-microphone-in-windows), then rerun `parakit doctor`.

## Hotkey

Parakit registers the [push-to-talk shortcut](running.md#first-run) through Win32's `RegisterHotKey`. If the chord is already registered, `parakit doctor` reports `hotkey FAIL`. Check whether a daemon is already running before changing any bindings. Doctor immediately releases the shortcuts it probes. Use verbose output to check the [optional Qwen chord](models/qwen3-asr.md#prior-dictation-context).

If dictation does not start when you hold the chord, check your IME for a conflicting input-mode shortcut.

## Insertion

Parakit checks the foreground window before sending input with `SendInput`. If the target cannot be captured or verified, automatic insertion is skipped. Windows can block input from a lower-privilege Parakit process to an elevated target. When possible, run the target app without elevation. See the [clipboard staging policy](running.md#clipboard-staging-and-restore).

Parakit uses a clipboard-update listener to time restoration and falls back to a delay when it cannot observe the update. A clipboard write observed during the final focus check cancels paste and preserves the newer copy.

If you enable Windows clipboard history, use Win+V to recover transcripts after Parakit restores the active clipboard. See [insertion outcomes](logging.md#insertion-outcomes).

## `doctor --deep`

Run `parakit doctor --deep` from an unlocked interactive desktop. In `standard` or `terminal` mode it briefly focuses a visible Win32 edit window and sends the configured chord. It checks the text in the window and reads back the restored clipboard. A competing clipboard copy is preserved and can make the restore check fail. If the probe clicks the window to focus it, the cursor returns to its original position. In `direct` mode the command performs preflight only.

For clipboard-history timing, receiving-app behavior, and native inference checks, see [Windows validation](dev/model-validation.md#windows-cpu-and-supported-gpu-backends).
