# Windows Desktop Setup

## Build

Use a native Windows terminal to launch the daemon. See [Windows installation](../scripts/windows/README.md) and [first run](running.md#first-run).

## Microphone Permissions

On Windows 11, open Settings > Privacy & security > Microphone. On Windows 10, open Settings > Privacy > Microphone. Enable access for the device, for apps, and for desktop apps, then rerun `parakit doctor`. See [Microsoft's permission instructions](https://support.microsoft.com/en-us/windows/privacy/turn-on-app-permissions-for-your-microphone-in-windows).

## Hotkey

Parakit registers the [push-to-talk shortcut](running.md#first-run) through Win32's `RegisterHotKey`. If `Ctrl+Space` is already registered, `parakit doctor` reports `hotkey FAIL`. Run `parakit status` to check whether your own daemon holds it. Doctor releases each shortcut immediately after probing it. Use verbose output to check the [optional Ctrl+Alt+Space chord](models/qwen3-asr.md#prior-dictation-context).

Use Left Alt for the optional chord, whether you use it for Qwen context or have enabled `hotkey.context_fallback` for another model. Registering it also reserves `AltGr+Space`, which starts no recording. To preserve that binding with Qwen, move context to the original shortcut or disable context. With other models, leave `hotkey.context_fallback` off.

If dictation does not start when you hold the chord, check your IME for a conflicting input-mode shortcut.

## Insertion

Parakit checks that the same foreground window, process, and thread are active before it sends input with `SendInput`. Automatic insertion requires a verified target. Windows can block input from a lower-privilege process to an elevated target. When possible, run the target app without elevation. See the [Win32 input restrictions](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput#remarks) and [clipboard staging policy](running.md#clipboard-staging-and-restore).

Parakit waits for a clipboard-update notification and gives Windows clipboard history a short grace period before restoring. When the listener is unavailable, it uses a fixed delay.

If you enable Windows clipboard history, use Win+V to recover transcripts after Parakit restores the active clipboard. See [insertion outcomes](logging.md#insertion-outcomes).

## `doctor --deep`

Run `parakit doctor --deep` from an unlocked interactive desktop. In `standard` or `terminal` mode it briefly focuses a visible Win32 edit window and sends the configured paste chord. It checks the text in the window and reads back the restored clipboard. A competing clipboard copy is preserved and can make the restore check fail. If the probe clicks the window to focus it, the cursor returns to its original position. In `direct` mode the command performs preflight only.

For clipboard-history timing, receiving-app behavior, and native inference checks, see [Windows validation](dev/model-validation.md#windows-cpu-and-supported-gpu-backends).
