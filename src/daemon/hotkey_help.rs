//! Shared user-facing hotkey diagnostics.

#[cfg(target_os = "linux")]
const REGISTERED_LINUX_FIX: &str = "fix:
  - Use an X11 session; Wayland is intentionally rejected.
  - Disable any desktop shortcut, input method, or remapper that already owns Ctrl+Space.
  - The optional chord for Qwen context or hotkey.context_fallback is Ctrl+Left Alt+Space. If it is busy, Ctrl+Space remains available.
  - On GNOME/Ubuntu, check Settings > Keyboard > Keyboard Shortcuts > Typing/Input Sources, or run:
      gsettings get org.gnome.desktop.wm.keybindings switch-input-source
      gsettings get org.gnome.desktop.wm.keybindings switch-input-source-backward
  - Re-run: parakit doctor
  - The experimental evdev/uinput keyboard proxy is available with: parakit start --hotkey-backend evdev-proxy-experimental";

#[cfg(target_os = "linux")]
const X11_LISTEN_LINUX_FIX: &str = "fix:
  - Use an X11 session; Wayland is intentionally rejected.
  - Re-run: parakit start --hotkey-backend x11-listen
  - This backend passively listens only; it does not grab, suppress, or forward keyboard events.";

#[cfg(target_os = "linux")]
/// Append registered-X11 hotkey remediation steps.
///
/// # Arguments
///
/// * `out` - Diagnostic buffer to append to.
pub(crate) fn write_registered_linux_fix(out: &mut String) {
    push_line(out, REGISTERED_LINUX_FIX);
}

#[cfg(target_os = "linux")]
/// Append passive-X11 listener remediation steps.
///
/// # Arguments
///
/// * `out` - Diagnostic buffer to append to.
pub(crate) fn write_x11_listen_linux_fix(out: &mut String) {
    push_line(out, X11_LISTEN_LINUX_FIX);
}

#[cfg(target_os = "linux")]
/// Append evdev/uinput remediation steps.
///
/// # Arguments
///
/// * `out` - Diagnostic buffer to append to.
/// * `user` - Desktop user name to show in group-membership guidance.
pub(crate) fn write_evdev_linux_fix(out: &mut String, user: &str) {
    push_line(out, &evdev_linux_fix(user));
}

#[cfg(target_os = "linux")]
/// Build the shared `<intro>` / current-session / `Checks:` / `<fix>` shape
/// every Linux backend's runtime failure help follows.
///
/// # Arguments
///
/// * `intro` - Backend-specific opening sentence.
/// * `checks` - Lines listed under `Checks:`, in order.
/// * `fix` - Backend-specific fix block appended after the checks.
///
/// # Returns
///
/// Multi-line diagnostic text including the current session context.
fn linux_failure_help(intro: &str, checks: &[&str], fix: &str) -> String {
    let (session, display) = linux_session_context();
    let mut help = format!(
        "{intro}\nCurrent session: XDG_SESSION_TYPE={session}, DISPLAY={display}\nChecks:\n"
    );
    for check in checks {
        help.push_str(check);
        help.push('\n');
    }
    help.push_str(fix);
    help
}

#[cfg(target_os = "linux")]
/// Build runtime failure help for the registered-X11 backend.
///
/// # Returns
///
/// Multi-line diagnostic text including the current session context.
pub(crate) fn registered_linux_failure_help() -> String {
    linux_failure_help(
        "Linux default hotkey capture registers Ctrl+Space with the X11 session.",
        &[
            "parakit doctor --verbose",
            "confirm no desktop shortcut or input method already owns Ctrl+Space",
        ],
        REGISTERED_LINUX_FIX,
    )
}

#[cfg(target_os = "linux")]
/// Build runtime failure help for the passive-X11 listener backend.
///
/// # Returns
///
/// Multi-line diagnostic text including the current session context.
pub(crate) fn x11_listen_linux_failure_help() -> String {
    linux_failure_help(
        "The x11-listen backend passively observes Ctrl+Space with rdev::listen.",
        &["parakit doctor --verbose --hotkey-backend x11-listen"],
        X11_LISTEN_LINUX_FIX,
    )
}

#[cfg(target_os = "linux")]
/// Build runtime failure help for the evdev/uinput backend.
///
/// # Returns
///
/// Multi-line diagnostic text including the current session context.
pub(crate) fn evdev_linux_failure_help() -> String {
    let user = std::env::var("USER").unwrap_or_else(|_| "$USER".to_string());
    linux_failure_help(
        "The evdev-proxy-experimental backend uses an evdev keyboard grab and uinput forwarding device.",
        &[
            "id -nG | tr ' ' '\\n' | grep '^input$'",
            "ls -l /dev/uinput /dev/input/event* | head",
        ],
        &evdev_linux_fix(&user),
    )
}

#[cfg(target_os = "macos")]
/// Shared macOS event-tap permission remediation steps.
pub(crate) const MACOS_EVENT_TAP_FIX: &str = "fix:
  - Check Accessibility for the app that launches parakit in System Settings > Privacy & Security > Accessibility.
  - If already enabled, fully quit and reopen that app, especially after a terminal update; an enabled switch can coexist with a denied running process.
  - After granting Accessibility, retry startup. If the daemon is running, use parakit restart to recreate the event tap.
  - If you use Qwen context or hotkey.context_fallback, disable any input-source shortcut using Left Control+Left Option+Space.
  - Re-run: parakit doctor";

#[cfg(target_os = "macos")]
/// Append macOS event-tap permission remediation steps.
///
/// # Arguments
///
/// * `out` - Diagnostic buffer to append to.
pub(crate) fn write_macos_event_tap_fix(out: &mut String) {
    push_line(out, MACOS_EVENT_TAP_FIX);
}

#[cfg(target_os = "macos")]
/// Build runtime failure help for the macOS event-tap backend.
///
/// # Returns
///
/// Multi-line diagnostic text explaining the event-tap permission requirements.
pub(crate) fn macos_failure_help() -> String {
    format!(
        "macOS hotkey capture uses Left Control+Space and requires Accessibility for the app that launches parakit.\n{}",
        MACOS_EVENT_TAP_FIX
    )
}

#[cfg(target_os = "windows")]
const WINDOWS_HOTKEY_FIX: &str = "fix:
  - Close any application that already owns Ctrl+Space.
  - The optional chord for Qwen context or hotkey.context_fallback is Ctrl+Left Alt+Space. If it is busy, Ctrl+Space remains available.
  - Registering the optional chord consumes Ctrl+Right Alt+Space and AltGr+Space without recording. To preserve AltGr+Space with Qwen, set qwen.context_on_default_hotkey=true or qwen.context_dictations=0. For other models, set hotkey.context_fallback=false. If the daemon is running, use parakit restart to apply the setting.
  - Re-run: parakit doctor
  - Elevated target apps may still reject paste input from a normal user process.";

#[cfg(target_os = "windows")]
/// Append Windows registered-hotkey remediation steps.
///
/// # Arguments
///
/// * `out` - Diagnostic buffer to append to.
pub(crate) fn write_windows_hotkey_fix(out: &mut String) {
    push_line(out, WINDOWS_HOTKEY_FIX);
}

#[cfg(target_os = "windows")]
/// Build runtime failure help for the Windows registered-hotkey backend.
///
/// # Returns
///
/// Multi-line diagnostic text explaining registration and elevation failures.
pub(crate) fn windows_failure_help() -> String {
    format!("Windows hotkey capture uses RegisterHotKey(Ctrl+Space).\n{WINDOWS_HOTKEY_FIX}")
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn push_line(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

#[cfg(target_os = "linux")]
fn linux_session_context() -> (String, String) {
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".to_string());
    let display = std::env::var("DISPLAY").unwrap_or_else(|_| "<unset>".to_string());
    (session, display)
}

#[cfg(target_os = "linux")]
fn evdev_linux_fix(user: &str) -> String {
    format!(
        "fix:\n  - Grant the desktop user read access to /dev/input/event*:\n      sudo usermod -aG input {user}\n  - Ensure /dev/uinput is writable by the desktop user. On many distros this needs a uinput udev rule.\n  - After changing groups or udev rules, log out completely and log back in, or reboot.\n  - Verify the fresh session:\n      id -nG | tr ' ' '\\n' | grep '^input$'\n      ls -l /dev/uinput /dev/input/event* | head\n  - Then run: parakit start --hotkey-backend evdev-proxy-experimental\n  - Do not run parakit with sudo; audio, clipboard, and insertion belong to the desktop user."
    )
}
