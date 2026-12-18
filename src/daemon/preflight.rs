//! Runtime preflight checks for desktop input and hotkey permissions.

use anyhow::{bail, Result};
use parakit::build_info;
use parakit::outln;
use std::fmt::Write as _;

use super::hotkey::HotkeyBackend;
#[cfg(target_os = "linux")]
use super::hotkey::LinuxHotkeyRoute;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use super::hotkey_help;
use super::inject::{self, FocusSource, PasteMode};
use super::instance;

#[cfg(target_os = "linux")]
#[path = "preflight_ibus.rs"]
mod ibus;

/// Run blocking daemon preflight checks before expensive startup work.
///
/// # Arguments
///
/// * `backend` - Selected hotkey backend to validate.
///
/// # Returns
///
/// Returns `Ok(())` when no blocking hotkey problem was detected.
///
/// # Errors
///
/// Returns an actionable error when the global hotkey backend is known to be
/// unavailable in the current desktop session.
pub fn ensure_hotkey_ready(backend: HotkeyBackend) -> Result<()> {
    let report = hotkey_report(backend, true);
    if report.blocking {
        bail!("{}", report.summary);
    }
    Ok(())
}

/// Run diagnostics and return whether daemon startup should proceed.
///
/// # Arguments
///
/// * `quiet` - Suppress stdout when true.
/// * `verbose` - Print diagnostic details when true.
/// * `paste_mode` - Insertion mode to validate.
/// * `deep` - Run the platform insertion smoke test when true.
/// * `backend` - Selected hotkey backend to validate.
/// * `focus_source` - Resolved insertion transport and native connection.
/// * `model_device` - Result of checking the local model and requested device prerequisites.
///
/// # Returns
///
/// `true` when no blocking problem was detected.
pub fn print_doctor(
    quiet: bool,
    verbose: bool,
    paste_mode: PasteMode,
    deep: bool,
    backend: HotkeyBackend,
    focus_source: &FocusSource,
    model_device: &Result<()>,
) -> bool {
    #[cfg(target_os = "linux")]
    let native_probe = focus_source
        .uses_native()
        .then(super::desktop::ibus::probe_status);
    #[cfg(target_os = "linux")]
    let report = match native_probe.as_ref() {
        Some(probe) => ibus::hotkey_report(probe),
        None => hotkey_report(backend, !quiet),
    };
    #[cfg(not(target_os = "linux"))]
    let report = hotkey_report(backend, !quiet);
    let daemon_lock = singleton_lock_probe();
    let mic = super::audio::probe_default_input();
    #[cfg(target_os = "linux")]
    let native = native_probe.is_some();
    #[cfg(not(target_os = "linux"))]
    let native = {
        let _ = focus_source;
        false
    };
    #[cfg(target_os = "linux")]
    let native_insertion = native_probe.as_ref().map(ibus::insertion_check);
    #[cfg(not(target_os = "linux"))]
    let native_insertion: Option<Result<()>> = None;
    let insertion = {
        if let Some(result) = native_insertion {
            result
        } else if deep {
            inject::smoke_test(paste_mode)
        } else {
            inject::preflight(paste_mode)
        }
    };
    let insertion_label = if native {
        "IBus connection and registration checks (reception unverified)".to_owned()
    } else if deep {
        format!("{} guarded smoke test", paste_mode.label())
    } else {
        format!("{} preflight", paste_mode.label())
    };
    let ok = doctor_ready(&report, &daemon_lock, &mic, &insertion, model_device);

    if quiet {
        return ok;
    }

    // Readiness decides the exit status; a closed stdout only cuts the report
    // short.
    let _ = if verbose {
        print_doctor_details(
            &report,
            &daemon_lock,
            &mic,
            &insertion,
            &insertion_label,
            model_device,
        )
    } else {
        print_doctor_summary(
            &report,
            &daemon_lock,
            &mic,
            &insertion,
            &insertion_label,
            model_device,
            ok,
        )
    };
    #[cfg(target_os = "linux")]
    if let Some(probe) = native_probe.as_ref() {
        let _ = outln!(
            "{}",
            ibus::insertion_details(focus_source, probe, deep).trim_end()
        );
    }

    ok
}

struct HotkeyReport {
    blocking: bool,
    status: String,
    summary: String,
    details: String,
}

fn print_doctor_summary(
    report: &HotkeyReport,
    daemon_lock: &Result<()>,
    mic: &Result<super::audio::MicInfo>,
    insertion: &Result<()>,
    insertion_label: &str,
    model_device: &Result<()>,
    ok: bool,
) -> Result<()> {
    outln!("parakit doctor: {}", if ok { "OK" } else { "FAIL" })?;
    print_status_line("hotkey", !report.blocking, &report.status)?;
    match daemon_lock {
        Ok(()) => print_status_line("daemon", true, "no existing daemon lock")?,
        Err(err) => print_status_line("daemon", false, &format!("{err:#}"))?,
    }
    match mic {
        Ok(mic) => print_status_line("mic", true, &mic.summary())?,
        Err(err) => print_status_line("mic", false, &format!("{err:#}"))?,
    }
    match insertion {
        Ok(()) => print_status_line("insertion", true, insertion_label)?,
        Err(err) => print_status_line("insertion", false, &format!("{err:#}"))?,
    }
    print_model_device_status(model_device)?;

    if !ok {
        outln!("  details:     rerun this command with --verbose")?;
    }
    Ok(())
}

fn print_status_line(label: &str, ok: bool, detail: &str) -> Result<()> {
    outln!(
        "  {label:<12} {} ({detail})",
        if ok { "OK " } else { "FAIL" }
    )
}

fn print_model_device_status(model_device: &Result<()>) -> Result<()> {
    match model_device {
        Ok(()) => print_status_line("model/device", true, "local prerequisites"),
        Err(err) => print_status_line("model/device", false, &format!("{err:#}")),
    }
}

fn print_doctor_details(
    report: &HotkeyReport,
    daemon_lock: &Result<()>,
    mic: &Result<super::audio::MicInfo>,
    insertion: &Result<()>,
    insertion_label: &str,
    model_device: &Result<()>,
) -> Result<()> {
    outln!("{}", report.details.trim_end())?;
    match daemon_lock {
        Ok(()) => outln!("  daemon lock:   OK")?,
        Err(err) => outln!("  daemon lock:   FAIL ({err:#})")?,
    }
    match mic {
        Ok(mic) => {
            outln!("  mic:            {}", mic.summary())?;
            for line in mic.detail_lines() {
                outln!("  audio detail:   {line}")?;
            }
            outln!("  audio status:   OK")?;
        }
        Err(err) => {
            outln!("  mic:            unavailable ({err:#})")?;
            outln!("  audio status:   FAIL")?;
        }
    }
    match insertion {
        Ok(()) => outln!("  insertion:     OK ({insertion_label})")?,
        Err(err) => outln!("  insertion:     FAIL ({err:#})")?,
    }
    print_model_device_status(model_device)?;
    outln!("  build:")?;
    for line in build_info::diagnostic_lines() {
        outln!("    {line}")?;
    }
    print_compute_details()
}

#[cfg(feature = "bundled")]
fn print_compute_details() -> Result<()> {
    outln!("  compute:")?;
    #[cfg(target_os = "macos")]
    for line in super::macos::architecture_warning_lines() {
        outln!("    {line}")?;
    }
    let devices = super::stderr::with_stderr_suppressed(parakit::inference::gpu::devices);
    if devices.is_empty() {
        outln!("    no ggml devices reported")?;
    } else {
        for device in &devices {
            outln!("    {}", device.diagnostic_line())?;
        }
        if let Some(device) = parakit::inference::gpu::preferred_gpu_device_in(&devices) {
            outln!("    auto selects: {}", device.diagnostic_line())?;
        }
    }
    if build_info::accelerator_enabled()
        && !devices
            .iter()
            .any(parakit::inference::gpu::DeviceInfo::is_gpu_like)
    {
        outln!("    warning: accelerator build has no GPU or iGPU visible to ggml")?;
    }
    Ok(())
}

#[cfg(not(feature = "bundled"))]
fn print_compute_details() -> Result<()> {
    Ok(())
}

fn doctor_ready(
    report: &HotkeyReport,
    daemon_lock: &Result<()>,
    mic: &Result<super::audio::MicInfo>,
    insertion: &Result<()>,
    model_device: &Result<()>,
) -> bool {
    !report.blocking
        && daemon_lock.is_ok()
        && mic.is_ok()
        && insertion.is_ok()
        && model_device.is_ok()
}

fn singleton_lock_probe() -> Result<()> {
    if instance::singleton_lock_held()? {
        Err(instance::DaemonAlreadyRunning.into())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn linux_hotkey_startup_blocked(
    route: LinuxHotkeyRoute,
    desktop_ready: bool,
    evdev_ready: bool,
) -> bool {
    match route {
        LinuxHotkeyRoute::RegisteredX11 | LinuxHotkeyRoute::PassiveX11 => !desktop_ready,
        LinuxHotkeyRoute::EvdevProxy => !evdev_ready,
        LinuxHotkeyRoute::Ibus => !desktop_ready,
    }
}

#[cfg(target_os = "linux")]
fn hotkey_report(backend: HotkeyBackend, _prompt_accessibility: bool) -> HotkeyReport {
    let route = backend.linux_route();
    if route == LinuxHotkeyRoute::Ibus {
        return ibus::hotkey_report(&super::desktop::ibus::probe_status());
    }
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".to_string());
    let display = std::env::var("DISPLAY").unwrap_or_else(|_| "<unset>".to_string());
    let xauthority = std::env::var("XAUTHORITY").unwrap_or_else(|_| "<unset>".to_string());
    let user = std::env::var("USER").unwrap_or_else(|_| "$USER".to_string());
    let registered = if route == LinuxHotkeyRoute::RegisteredX11 {
        Some(super::hotkey::registered_hotkey_probe())
    } else {
        None
    };
    let registered_ready = registered.as_ref().is_some_and(|result| result.is_ok());
    let x11_listen =
        (route == LinuxHotkeyRoute::PassiveX11).then(super::session::ensure_x11_session_supported);
    let x11_listen_ready = x11_listen.as_ref().is_some_and(|result| result.is_ok());
    let x11_ready = match route {
        LinuxHotkeyRoute::RegisteredX11 => registered_ready,
        LinuxHotkeyRoute::PassiveX11 => x11_listen_ready,
        LinuxHotkeyRoute::EvdevProxy | LinuxHotkeyRoute::Ibus => false,
    };
    let evdev = (route == LinuxHotkeyRoute::EvdevProxy).then(evdev_report);
    let evdev_ready = evdev
        .as_ref()
        .is_some_and(EvdevReport::grab_likely_available);
    let blocking = linux_hotkey_startup_blocked(route, x11_ready, evdev_ready);
    let status = linux_hotkey_status(
        route,
        registered.as_ref(),
        x11_listen.as_ref(),
        evdev.as_ref(),
    );

    let mut details = String::new();
    writeln!(&mut details, "parakit doctor").unwrap();
    writeln!(
        &mut details,
        "  session:        XDG_SESSION_TYPE={session}, DISPLAY={display}"
    )
    .unwrap();
    writeln!(&mut details, "  xauthority:     {xauthority}").unwrap();
    writeln!(&mut details, "  selected:       {}", backend.label()).unwrap();
    match registered.as_ref() {
        Some(Ok(())) => writeln!(&mut details, "  registered:     Ctrl+Space available").unwrap(),
        Some(Err(err)) => {
            writeln!(&mut details, "  registered:     unavailable ({err:#})").unwrap();
        }
        None => writeln!(&mut details, "  registered:     not selected").unwrap(),
    }
    if registered.is_some() {
        match super::hotkey::context_hotkey_probe() {
            Ok(()) => writeln!(
                &mut details,
                "  context hotkey: Ctrl+Alt+Space available (Qwen context or hotkey.context_fallback)"
            )
            .unwrap(),
            Err(err) => writeln!(
                &mut details,
                "  context hotkey: unavailable ({err:#}); ordinary dictation remains available"
            )
            .unwrap(),
        }
    }
    match x11_listen.as_ref() {
        Some(Ok(())) => writeln!(&mut details, "  x11-listen:     session available").unwrap(),
        Some(Err(err)) => {
            writeln!(&mut details, "  x11-listen:     unavailable ({err:#})").unwrap();
        }
        None => writeln!(&mut details, "  x11-listen:     not selected").unwrap(),
    }

    if let Some(evdev) = &evdev {
        writeln!(
            &mut details,
            "  evdev-proxy:    keyboard grab ({})",
            evdev.status_label()
        )
        .unwrap();
        writeln!(
            &mut details,
            "  input devices:  {} event device(s), {} readable, {} permission denied",
            evdev.event_devices, evdev.readable, evdev.denied
        )
        .unwrap();
        writeln!(
            &mut details,
            "  hotkey devices: {} Ctrl+Space keyboard candidate(s)",
            evdev.hotkey_keyboards
        )
        .unwrap();
        match &evdev.uinput_error {
            Some(err) => writeln!(&mut details, "  uinput:         unavailable ({err})").unwrap(),
            None => writeln!(&mut details, "  uinput:         writable").unwrap(),
        };
        if !evdev.other_errors.is_empty() {
            writeln!(&mut details, "  input errors:").unwrap();
            for err in &evdev.other_errors {
                writeln!(&mut details, "    {err}").unwrap();
            }
        }
    } else {
        writeln!(
            &mut details,
            "  evdev-proxy:    not selected (/dev/input and /dev/uinput not checked)"
        )
        .unwrap();
    }

    if blocking {
        writeln!(&mut details, "  status:         FAIL").unwrap();
        match route {
            LinuxHotkeyRoute::Ibus => unreachable!("IBus has its own readiness report"),
            LinuxHotkeyRoute::RegisteredX11 => {
                hotkey_help::write_registered_linux_fix(&mut details);
            }
            LinuxHotkeyRoute::PassiveX11 => {
                hotkey_help::write_x11_listen_linux_fix(&mut details);
            }
            LinuxHotkeyRoute::EvdevProxy => {
                hotkey_help::write_evdev_linux_fix(&mut details, &user);
            }
        }
    } else {
        writeln!(&mut details, "  status:         OK ({})", route.label()).unwrap();
    }
    append_wsl_warning(&mut details);

    let summary = if blocking {
        let mut summary = String::new();
        writeln!(&mut summary, "hotkey preflight failed before model startup").unwrap();
        writeln!(&mut summary, "selected backend: {}", backend.label()).unwrap();
        writeln!(
            &mut summary,
            "session: XDG_SESSION_TYPE={session}, DISPLAY={display}, XAUTHORITY={xauthority}"
        )
        .unwrap();
        match route {
            LinuxHotkeyRoute::Ibus => unreachable!("IBus has its own readiness report"),
            LinuxHotkeyRoute::RegisteredX11 => {
                if let Some(Err(err)) = registered.as_ref() {
                    writeln!(&mut summary, "registered hotkey: unavailable ({err:#})").unwrap();
                }
                hotkey_help::write_registered_linux_fix(&mut summary);
            }
            LinuxHotkeyRoute::PassiveX11 => {
                if let Some(Err(err)) = x11_listen.as_ref() {
                    writeln!(&mut summary, "x11-listen: unavailable ({err:#})").unwrap();
                }
                hotkey_help::write_x11_listen_linux_fix(&mut summary);
            }
            LinuxHotkeyRoute::EvdevProxy => {
                if let Some(evdev) = &evdev {
                    writeln!(
                        &mut summary,
                        "evdev-proxy backend: {} device(s), {} readable, {} Ctrl+Space keyboard candidate(s), {} permission denied",
                        evdev.event_devices, evdev.readable, evdev.hotkey_keyboards, evdev.denied
                    )
                    .unwrap();
                    if let Some(err) = &evdev.uinput_error {
                        writeln!(&mut summary, "uinput: unavailable ({err})").unwrap();
                    }
                    hotkey_help::write_evdev_linux_fix(&mut summary, &user);
                }
            }
        }
        summary
    } else {
        format!("hotkey preflight passed with {}", route.label())
    };

    HotkeyReport {
        blocking,
        status,
        summary,
        details,
    }
}

#[cfg(target_os = "linux")]
fn append_wsl_warning(details: &mut String) {
    if !super::wsl::running_under_wsl() {
        return;
    }
    writeln!(details, "  wsl:            detected").unwrap();
    writeln!(details, "  note:           {}", super::wsl::warning()).unwrap();
}

#[cfg(target_os = "linux")]
struct EvdevReport {
    event_devices: usize,
    readable: usize,
    hotkey_keyboards: usize,
    denied: usize,
    uinput_writable: bool,
    uinput_error: Option<String>,
    other_errors: Vec<String>,
}

#[cfg(target_os = "linux")]
impl EvdevReport {
    fn readiness(&self) -> EvdevReadiness {
        if !self.uinput_writable {
            EvdevReadiness::UinputUnavailable
        } else if self.hotkey_keyboards == 0 {
            EvdevReadiness::NoKeyboardCandidates
        } else if self.other_errors.is_empty() {
            EvdevReadiness::Ready
        } else {
            EvdevReadiness::InputScanErrors
        }
    }

    fn grab_likely_available(&self) -> bool {
        self.readiness() == EvdevReadiness::Ready
    }

    fn status_label(&self) -> &'static str {
        match self.readiness() {
            EvdevReadiness::Ready => "ready",
            EvdevReadiness::UinputUnavailable => "uinput unavailable",
            EvdevReadiness::NoKeyboardCandidates => "no keyboard candidates",
            EvdevReadiness::InputScanErrors => "input scan errors",
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EvdevReadiness {
    Ready,
    UinputUnavailable,
    NoKeyboardCandidates,
    InputScanErrors,
}

#[cfg(target_os = "linux")]
fn linux_hotkey_status(
    route: LinuxHotkeyRoute,
    registered: Option<&Result<()>>,
    x11_listen: Option<&Result<()>>,
    evdev: Option<&EvdevReport>,
) -> String {
    if route == LinuxHotkeyRoute::RegisteredX11 {
        return match registered {
            Some(Ok(())) => format!("{} ready", route.label()),
            Some(Err(err)) => format!("registered Ctrl+Space unavailable ({err:#})"),
            _ => "registered Ctrl+Space unavailable".to_string(),
        };
    }

    if route == LinuxHotkeyRoute::PassiveX11 {
        return match x11_listen {
            Some(Ok(())) => format!("{} ready", route.label()),
            Some(Err(err)) => format!("passive X11 listen unavailable ({err:#})"),
            _ => "passive X11 listen unavailable".to_string(),
        };
    }

    let Some(evdev) = evdev else {
        return "evdev-proxy unavailable".to_string();
    };
    match evdev.readiness() {
        EvdevReadiness::Ready => format!("{} ready", route.label()),
        EvdevReadiness::UinputUnavailable => "uinput unavailable".to_string(),
        EvdevReadiness::NoKeyboardCandidates => format!(
            "no Ctrl+Space keyboard device found ({} input device(s) readable)",
            evdev.readable
        ),
        EvdevReadiness::InputScanErrors => "input device scan errors".to_string(),
    }
}

#[cfg(target_os = "linux")]
fn evdev_report() -> EvdevReport {
    use std::fs::{File, OpenOptions};
    use std::io::ErrorKind;

    let mut event_devices = 0_usize;
    let mut readable = 0_usize;
    let mut hotkey_keyboards = 0_usize;
    let mut denied = 0_usize;
    let mut other_errors = Vec::new();

    match super::hotkey::linux_event_device_paths() {
        Ok(paths) => {
            for path in paths {
                event_devices += 1;
                match File::open(&path) {
                    Ok(file) => {
                        readable += 1;
                        if evdev_rs::Device::new_from_fd(file)
                            .is_ok_and(|device| super::hotkey::linux_device_has_ctrl_space(&device))
                        {
                            hotkey_keyboards += 1;
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::PermissionDenied => denied += 1,
                    Err(err) => other_errors.push(format!("{}: {err}", path.display())),
                }
            }
        }
        Err(err) => {
            other_errors.push(format!("/dev/input: {err}"));
        }
    }

    let (uinput_writable, uinput_error) = match OpenOptions::new().write(true).open("/dev/uinput") {
        Ok(_) => (true, None),
        Err(err) => (false, Some(err.to_string())),
    };

    EvdevReport {
        event_devices,
        readable,
        hotkey_keyboards,
        denied,
        uinput_writable,
        uinput_error,
        other_errors,
    }
}

#[cfg(target_os = "macos")]
fn hotkey_report(_backend: HotkeyBackend, prompt_accessibility: bool) -> HotkeyReport {
    let permissions = super::macos::permission_report(prompt_accessibility);
    let blocking = macos_hotkey_startup_blocked(&permissions);
    let mut details = String::new();
    writeln!(&mut details, "parakit doctor").unwrap();
    writeln!(
        &mut details,
        "  hotkey backend: CoreGraphics session event tap"
    )
    .unwrap();
    writeln!(&mut details, "  ptt hotkey:     Left Control+Space").unwrap();
    writeln!(
        &mut details,
        "  accessibility: {}",
        permissions.accessibility.label()
    )
    .unwrap();
    writeln!(
        &mut details,
        "  input monitor: {} (listen-only; not required for this hotkey)",
        permissions.input_monitoring.label()
    )
    .unwrap();
    writeln!(
        &mut details,
        "  microphone:    {}",
        permissions.microphone.label()
    )
    .unwrap();
    if blocking {
        writeln!(&mut details, "  status:        FAIL").unwrap();
        hotkey_help::write_macos_event_tap_fix(&mut details);
    } else {
        writeln!(&mut details, "  status:        OK").unwrap();
    }
    let status = macos_hotkey_status(&permissions);
    let summary = if blocking {
        details.clone()
    } else {
        "macOS Accessibility granted; hotkey Left Control+Space".to_string()
    };
    HotkeyReport {
        blocking,
        status,
        summary,
        details,
    }
}

#[cfg(target_os = "macos")]
fn macos_hotkey_startup_blocked(permissions: &super::macos::PermissionReport) -> bool {
    // The default (modifying) tap suppresses the PTT chord and uses Accessibility.
    // Input Monitoring is the separate authorization for listen-only taps.
    !permissions.event_tap_ready()
}

#[cfg(target_os = "macos")]
fn macos_hotkey_status(permissions: &super::macos::PermissionReport) -> String {
    if permissions.event_tap_ready() {
        "macOS Accessibility ready for Left Control+Space".to_string()
    } else {
        "macOS Accessibility permission missing".to_string()
    }
}

#[cfg(target_os = "windows")]
fn hotkey_report(_backend: HotkeyBackend, _prompt_accessibility: bool) -> HotkeyReport {
    let registered = super::windows_input::registered_hotkey_probe();
    let security = super::windows_security::current_process_security_report();
    let blocking = registered.is_err();
    let mut details = String::new();
    writeln!(&mut details, "parakit doctor").unwrap();
    writeln!(&mut details, "  hotkey backend: RegisterHotKey Ctrl+Space").unwrap();
    match &registered {
        Ok(()) => writeln!(&mut details, "  registered:     Ctrl+Space available").unwrap(),
        Err(err) => writeln!(&mut details, "  registered:     unavailable ({err:#})").unwrap(),
    }
    match super::windows_input::context_hotkey_probe() {
        Ok(()) => writeln!(
            &mut details,
            "  context hotkey: Ctrl+Alt+Space available (Qwen context or hotkey.context_fallback)"
        )
        .unwrap(),
        Err(err) => writeln!(
            &mut details,
            "  context hotkey: unavailable ({err:#}); ordinary dictation remains available"
        )
        .unwrap(),
    }
    writeln!(
        &mut details,
        "  elevated:       {}",
        security
            .elevated
            .map(|value| if value { "yes" } else { "no" })
            .unwrap_or("unknown")
    )
    .unwrap();
    writeln!(
        &mut details,
        "  integrity:      {}",
        security.integrity.as_deref().unwrap_or("unknown")
    )
    .unwrap();
    writeln!(
        &mut details,
        "  input note:     SendInput cannot inject into higher-integrity/elevated target applications"
    )
    .unwrap();
    if blocking {
        writeln!(&mut details, "  status:         FAIL").unwrap();
        hotkey_help::write_windows_hotkey_fix(&mut details);
    } else {
        writeln!(
            &mut details,
            "  status:         OK (registered Windows Ctrl+Space)"
        )
        .unwrap();
    }

    let status = match &registered {
        Ok(()) => "registered Windows Ctrl+Space ready".to_string(),
        Err(err) => format!("registered Ctrl+Space unavailable ({err:#})"),
    };
    let summary = if blocking {
        details.clone()
    } else {
        "hotkey preflight passed with registered Windows Ctrl+Space".to_string()
    };
    HotkeyReport {
        blocking,
        status,
        summary,
        details,
    }
}

#[cfg(test)]
#[path = "preflight_tests.rs"]
mod tests;
