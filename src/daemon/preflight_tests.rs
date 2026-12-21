//! Doctor readiness and hotkey backend selection regressions.

use super::super::audio::MicInfo;
use super::*;

#[test]
#[cfg(target_os = "linux")]
fn selected_hotkey_backend_controls_readiness() {
    let cases = [
        (LinuxHotkeyRoute::RegisteredX11, true, false, false),
        (LinuxHotkeyRoute::RegisteredX11, false, true, true),
        (LinuxHotkeyRoute::PassiveX11, true, false, false),
        (LinuxHotkeyRoute::PassiveX11, false, true, true),
        (LinuxHotkeyRoute::EvdevProxy, false, true, false),
        (LinuxHotkeyRoute::EvdevProxy, true, false, true),
        (LinuxHotkeyRoute::Ibus, true, false, false),
        (LinuxHotkeyRoute::Ibus, false, true, true),
    ];
    for (route, x11_ready, evdev_ready, expected) in cases {
        assert_eq!(
            linux_hotkey_startup_blocked(route, x11_ready, evdev_ready),
            expected,
            "route={route:?} x11_ready={x11_ready} evdev_ready={evdev_ready}"
        );
    }
}

#[cfg(target_os = "linux")]
fn evdev_report_with_hotkey_keyboards(hotkey_keyboards: usize) -> EvdevReport {
    EvdevReport {
        event_devices: 4,
        readable: 1,
        hotkey_keyboards,
        denied: 3,
        uinput_writable: true,
        uinput_error: None,
        other_errors: Vec::new(),
    }
}

#[test]
#[cfg(target_os = "linux")]
fn evdev_readiness_requires_a_candidate_but_allows_denied_non_candidates() {
    for (name, hotkey_keyboards, ready, status) in [
        ("denied non-candidates are allowed", 1, true, "ready"),
        (
            "hotkey candidate is required",
            0,
            false,
            "no keyboard candidates",
        ),
    ] {
        let report = evdev_report_with_hotkey_keyboards(hotkey_keyboards);

        assert_eq!(report.grab_likely_available(), ready, "{name}");
        assert_eq!(report.status_label(), status, "{name}");
    }
}

#[cfg(target_os = "macos")]
fn macos_permissions(
    accessibility: super::super::macos::PermissionStatus,
    input_monitoring: super::super::macos::PermissionStatus,
) -> super::super::macos::PermissionReport {
    super::super::macos::PermissionReport {
        accessibility,
        microphone: super::super::macos::PermissionStatus::Granted,
        input_monitoring,
    }
}

#[test]
#[cfg(target_os = "macos")]
fn macos_hotkey_readiness_requires_accessibility_only() {
    use super::super::macos::PermissionStatus;

    let ready = macos_permissions(PermissionStatus::Granted, PermissionStatus::Granted);
    assert!(!macos_hotkey_startup_blocked(&ready));
    assert_eq!(
        macos_hotkey_status(&ready),
        "macOS Accessibility ready for Left Control+Space"
    );

    let missing_input = macos_permissions(PermissionStatus::Granted, PermissionStatus::Denied);
    assert!(!macos_hotkey_startup_blocked(&missing_input));
    assert_eq!(
        macos_hotkey_status(&missing_input),
        "macOS Accessibility ready for Left Control+Space"
    );

    let missing_both = macos_permissions(PermissionStatus::Denied, PermissionStatus::NotDetermined);
    assert!(macos_hotkey_startup_blocked(&missing_both));
    assert_eq!(
        macos_hotkey_status(&missing_both),
        "macOS Accessibility permission missing"
    );
}

#[test]
fn doctor_ready_requires_model_device_prerequisites_and_free_daemon_lock() {
    let report = HotkeyReport {
        blocking: false,
        status: "ready".to_string(),
        summary: String::new(),
        details: String::new(),
    };
    let mic = Ok(MicInfo {
        name: "Test Mic".to_string(),
        input_rate: 16_000,
        channels: 1,
        sample_format: "F32".to_string(),
        source_id: None,
        resampling: false,
        config_note: None,
    });
    let insertion = Ok(());

    let free_lock = Ok(());
    let model_device = Ok(());
    assert!(doctor_ready(
        &report,
        &free_lock,
        &mic,
        &insertion,
        &model_device
    ));

    let held_lock: Result<()> = Err(anyhow::anyhow!("already running"));
    assert!(!doctor_ready(
        &report,
        &held_lock,
        &mic,
        &insertion,
        &model_device
    ));

    for error in ["quantizer missing", "ggml reports no GPU or iGPU devices"] {
        let model_device = Err(anyhow::anyhow!(error));
        assert!(
            !doctor_ready(&report, &free_lock, &mic, &insertion, &model_device),
            "{error}"
        );
    }
}
