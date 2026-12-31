/// Run the capture overlay and preserve the legacy Window result (exit code 3).
/// That compatibility result does not perform direct window capture.
pub fn run_capture_overlay_with_window(
    background_png: Option<&std::path::Path>,
) -> SelectionResult {
    let output = run_capture_binary(&[], background_png)?;

    match output.status.code() {
        Some(0) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_selection_json(stdout.trim())
        }
        Some(1) | None => Ok(OverlaySelection::Area(None)),
        Some(code) if code == OverlayExitCode::ForwardedToExistingOverlay as i32 => {
            Ok(OverlaySelection::Area(None))
        }
        Some(3) => Ok(OverlaySelection::Area(Some(SelectionArea {
            x: i32::MIN,
            y: i32::MIN,
            width: i32::MIN,
            height: i32::MIN,
        }))),
        Some(4) => {
            eprintln!("[capture_overlay] Window picker: switch to area mode requested");
            Ok(OverlaySelection::Area(Some(SelectionArea {
                x: i32::MIN + 1,
                y: i32::MIN,
                width: i32::MIN,
                height: i32::MIN,
            })))
        }
        Some(5) => {
            eprintln!("[capture_overlay] Window picker: switch to fullscreen mode requested");
            Ok(OverlaySelection::Area(Some(SelectionArea {
                x: i32::MIN + 2,
                y: i32::MIN,
                width: i32::MIN,
                height: i32::MIN,
            })))
        }
        Some(code) => Err(overlay_exit_error(
            "overlay",
            code,
            &String::from_utf8_lossy(&output.stderr),
        )),
    }
}

/// Run the native Qt capture overlay and return the selected area.
///
/// * `background_png` — optional path to a PNG screenshot to show as the
///   overlay background. If `None`, a dark semi-transparent overlay is used.
///
/// Exit code 3 remains on the legacy direct-window compatibility path; direct
/// capture is disabled. Use Quick Capture > Shot > Window in the GUI instead.
pub fn run_capture_overlay(background_png: Option<&std::path::Path>) -> SelectionResult {
    let output = run_capture_binary(&[], background_png)?;

    match output.status.code() {
        Some(0) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_selection_json(stdout.trim())
        }
        Some(1) | None => Ok(OverlaySelection::Area(None)),
        Some(code) if code == OverlayExitCode::ForwardedToExistingOverlay as i32 => {
            Ok(OverlaySelection::Area(None))
        }
        Some(3) => {
            eprintln!(
                "[capture_overlay] Window capture requested — launching GNOME DBus window capture"
            );
            let _ = capture_window_via_cpp();
            Ok(OverlaySelection::Area(None))
        }
        Some(code) => Err(overlay_exit_error(
            "overlay",
            code,
            &String::from_utf8_lossy(&output.stderr),
        )),
    }
}

/// Legacy direct window capture is disabled; Quick Capture > Shot > Window uses
/// desktop portal selection. Keep this API for compatibility.
pub fn capture_window_file_via_cpp() -> Result<PathBuf, SelectionError> {
    Err(SelectionError::InitError(
        "Legacy direct window capture is disabled. Use Quick Capture > Shot > Window instead."
            .into(),
    ))
}

pub fn capture_window_via_cpp() -> Result<CaptureData, SelectionError> {
    Err(SelectionError::InitError(
        "Legacy direct window capture is disabled. Use Quick Capture > Shot > Window instead."
            .into(),
    ))
}

pub fn capture_screen_file_via_cpp() -> Result<PathBuf, SelectionError> {
    if requires_portal_still_capture() {
        return capture_still_file_via_portal(false);
    }

    if should_use_gtk_layer_shell_selector() {
        eprintln!("[capture_overlay] Using native wlroots fullscreen capture");
        return capture_screen_file_via_wlroots();
    }

    let config = crate::config::load_config().sanitized();
    let mut args = vec!["--capture-screen".to_owned()];
    append_screenshot_timer_args(&mut args, &config);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_capture_binary(&args, None)?;

    match output.status.code() {
        Some(0) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_capture_screen_json(stdout.trim())
        }
        Some(1) | None => Err(SelectionError::Cancelled),
        Some(code) if code == OverlayExitCode::ForwardedToExistingOverlay as i32 => {
            Err(SelectionError::Cancelled)
        }
        Some(code) => Err(overlay_exit_error(
            "--capture-screen",
            code,
            &String::from_utf8_lossy(&output.stderr),
        )),
    }
}

pub fn capture_screen_via_cpp() -> Result<CaptureData, SelectionError> {
    if requires_portal_still_capture() {
        return capture_still_via_portal(false);
    }

    let path = capture_screen_file_via_cpp()?;
    let capture = load_capture_data_from_path(&path);
    let _ = std::fs::remove_file(&path);
    capture
}

pub fn open_recording_ui_via_cpp() -> Result<AreaCapturePathResult, SelectionError> {
    let config = crate::config::load_config();
    let extra_args = build_recording_ui_args(&config);
    let arg_refs: Vec<&str> = extra_args.iter().map(|s| s.as_str()).collect();
    let output = run_capture_binary(&arg_refs, None)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_area_capture_output_with_stderr(output.status.code(), stdout.trim(), stderr.trim())
}

pub fn open_quick_capture_via_cpp() -> Result<AreaCapturePathResult, SelectionError> {
    if should_use_gtk_layer_shell_selector() {
        eprintln!("[capture_overlay] Using ApexShot GTK capture menu on wlroots compositor");
        return open_quick_capture_via_gtk_layer_shell_wlroots();
    }

    let config = crate::config::load_config();
    let extra_args = build_quick_capture_args(&config);
    let arg_refs: Vec<&str> = extra_args.iter().map(String::as_str).collect();
    let output = run_capture_binary(&arg_refs, None)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_area_capture_output_with_stderr(output.status.code(), stdout.trim(), stderr.trim())
}

/// Show the layer-shell Quick Capture menu on the GTK main thread, then hand
/// its selection to the existing Qt capture flow.
pub fn open_quick_capture_via_layer_shell_menu_on_main_thread(
) -> Result<Option<AreaCapturePathResult>, SelectionError> {
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let gnome_setup_display = std::env::var("GNOME_SETUP_DISPLAY").ok();
    let gtk_layer_shell_selector = should_use_gtk_layer_shell_selector();
    let portal_only = crate::app_identity::portal_only();
    if !layer_shell_quick_capture_menu_environment_from_env(
        wayland_display.as_deref(),
        desktop.as_deref(),
        gnome_setup_display.as_deref(),
        gtk_layer_shell_selector,
        portal_only,
    ) {
        return Ok(None);
    }

    force_wayland_gdk_for_layer_shell();
    if let Err(error) = gtk4::init() {
        if gdk::Display::default().is_none() {
            eprintln!("[capture_overlay] GTK init failed for Quick Capture menu: {error}");
            return Ok(None);
        }
    }
    let layer_shell_supported = gtk4_layer_shell::is_supported();
    if !should_use_layer_shell_quick_capture_menu_from_env(
        wayland_display.as_deref(),
        desktop.as_deref(),
        gnome_setup_display.as_deref(),
        gtk_layer_shell_selector,
        portal_only,
        layer_shell_supported,
    ) || gdk::Display::default().is_none()
    {
        return Ok(None);
    }

    #[cfg(not(unix))]
    return Ok(None);

    #[cfg(unix)]
    {
        let Some(mut control_session) = CaptureMenuControlSession::start() else {
            return Ok(None);
        };
        let menu_target = match crate::overlay::default_target_monitor_choice() {
            Ok(target) => target,
            Err(error) => {
                eprintln!(
                    "[capture_overlay] Could not select a target for the layer-shell menu: {error}"
                );
                return Ok(None);
            }
        };
        let Some(control_receiver) = control_session.take_receiver() else {
            return Ok(None);
        };
        let Some(menu) = crate::overlay::choose_capture_mode_on_layer_shell(
            &menu_target,
            control_receiver,
        ) else {
            return Ok(None);
        };
        if menu.action == crate::overlay::CaptureMenuAction::Cancel {
            return Ok(Some(AreaCapturePathResult::Cancelled));
        }

        wait_for_layer_shell_overlay_to_unmap();

        let config = crate::config::load_config();
        let extra_args =
            build_quick_capture_args_with_menu(&config, menu).map_err(SelectionError::InitError)?;
        let arg_refs: Vec<&str> = extra_args.iter().map(String::as_str).collect();
        let output = run_capture_binary(&arg_refs, None)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        parse_area_capture_output_with_stderr(output.status.code(), stdout.trim(), stderr.trim())
            .map(Some)
    }
}

pub fn quick_capture_via_cpp() -> Result<AreaCaptureResult, SelectionError> {
    quick_capture_path_result_to_capture(open_quick_capture_via_cpp()?)
}

/// Show the layer-shell Quick Capture menu from a caller already on the GTK
/// main thread, returning `None` when the caller should use the existing route.
pub fn quick_capture_via_layer_shell_menu_on_main_thread(
) -> Result<Option<AreaCaptureResult>, SelectionError> {
    let Some(result) = open_quick_capture_via_layer_shell_menu_on_main_thread()? else {
        return Ok(None);
    };
    quick_capture_path_result_to_capture(result).map(Some)
}

fn quick_capture_path_result_to_capture(
    result: AreaCapturePathResult,
) -> Result<AreaCaptureResult, SelectionError> {
    match result {
        AreaCapturePathResult::Captured(path) => {
            let capture = load_capture_data_from_path(&path);
            let _ = std::fs::remove_file(&path);
            capture.map(AreaCaptureResult::Captured)
        }
        AreaCapturePathResult::CapturedOnDisplay(path, display) => {
            let capture = load_capture_data_from_path(&path);
            let _ = std::fs::remove_file(&path);
            capture.map(|capture| AreaCaptureResult::CapturedOnDisplay(capture, display))
        }
        AreaCapturePathResult::ScrollCaptured(path) => {
            let capture = load_capture_data_from_path(&path);
            let _ = std::fs::remove_file(&path);
            capture.map(AreaCaptureResult::ScrollCaptured)
        }
        AreaCapturePathResult::OcrRequested(capture) => {
            Ok(AreaCaptureResult::OcrRequested(capture))
        }
        AreaCapturePathResult::RecordingRequested(request) => {
            Ok(AreaCaptureResult::RecordingRequested(request))
        }
        AreaCapturePathResult::RecordingConfigUpdated | AreaCapturePathResult::Cancelled => {
            Ok(AreaCaptureResult::Cancelled)
        }
    }
}

pub fn capture_area_file_via_cpp() -> Result<AreaCapturePathResult, SelectionError> {
    if requires_portal_still_capture() {
        return capture_still_file_via_portal(true).map(AreaCapturePathResult::Captured);
    }

    if should_use_gtk_layer_shell_selector() {
        eprintln!(
            "[capture_overlay] Using ApexShot GTK layer-shell selector on wlroots compositor"
        );
        return capture_area_file_via_gtk_layer_shell_wlroots();
    }

    // Check config for remember selection
    let config = crate::config::load_config();
    let extra_args = build_area_init_args(&config);

    let arg_refs: Vec<&str> = extra_args.iter().map(|s| s.as_str()).collect();
    eprintln!(
        "[capture_overlay] capture_area_via_cpp: launching {:?}",
        arg_refs
    );
    let output = run_capture_binary(&arg_refs, None)?;
    let exit_code = output.status.code();
    eprintln!(
        "[capture_overlay] capture_area_via_cpp: --area-init exited with code {:?}",
        exit_code
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!(
        "[capture_overlay] capture_area_via_cpp: stdout = {:?}",
        stdout.trim()
    );

    parse_area_capture_output_with_stderr(exit_code, stdout.trim(), stderr.trim())
}

pub fn capture_area_via_cpp() -> Result<AreaCaptureResult, SelectionError> {
    if requires_portal_still_capture() {
        return capture_still_via_portal(true).map(AreaCaptureResult::Captured);
    }

    if should_use_gtk_layer_shell_selector() {
        eprintln!(
            "[capture_overlay] Using ApexShot GTK layer-shell selector on wlroots compositor"
        );
        return capture_area_via_gtk_layer_shell_wlroots();
    }

    match capture_area_file_via_cpp()? {
        AreaCapturePathResult::Captured(path) => {
            let capture = load_capture_data_from_path(&path);
            let _ = std::fs::remove_file(&path);
            capture.map(AreaCaptureResult::Captured)
        }
        AreaCapturePathResult::CapturedOnDisplay(path, display) => {
            let capture = load_capture_data_from_path(&path);
            let _ = std::fs::remove_file(&path);
            capture.map(|capture| AreaCaptureResult::CapturedOnDisplay(capture, display))
        }
        AreaCapturePathResult::ScrollCaptured(path) => {
            let capture = load_capture_data_from_path(&path);
            let _ = std::fs::remove_file(&path);
            capture.map(AreaCaptureResult::ScrollCaptured)
        }
        AreaCapturePathResult::OcrRequested(capture) => {
            Ok(AreaCaptureResult::OcrRequested(capture))
        }
        AreaCapturePathResult::RecordingRequested(request) => {
            Ok(AreaCaptureResult::RecordingRequested(request))
        }
        AreaCapturePathResult::RecordingConfigUpdated => Ok(AreaCaptureResult::Cancelled),
        AreaCapturePathResult::Cancelled => Ok(AreaCaptureResult::Cancelled),
    }
}

pub fn capture_crosshair_file_via_cpp() -> Result<PathBuf, SelectionError> {
    if requires_portal_still_capture() {
        return capture_still_file_via_portal(true);
    }

    if should_use_gtk_layer_shell_selector() {
        eprintln!(
            "[capture_overlay] Using ApexShot GTK layer-shell crosshair selector on wlroots compositor"
        );
        return capture_crosshair_file_via_gtk_layer_shell_wlroots();
    }

    let config = crate::config::load_config();
    let args = build_crosshair_args(&config);
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let output = run_capture_binary(&arg_refs, None)?;

    match output.status.code() {
        Some(0) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            remember_area_from_helper_output(&stdout);
            parse_capture_screen_json(&stdout)
        }
        Some(1) | None => Err(SelectionError::Cancelled),
        Some(code) if code == OverlayExitCode::ForwardedToExistingOverlay as i32 => {
            Err(SelectionError::Cancelled)
        }
        Some(code) => Err(overlay_exit_error(
            "crosshair mode",
            code,
            &String::from_utf8_lossy(&output.stderr),
        )),
    }
}

pub fn capture_crosshair_via_cpp() -> Result<AreaCaptureResult, SelectionError> {
    if requires_portal_still_capture() {
        return capture_still_via_portal(true).map(AreaCaptureResult::Captured);
    }

    if should_use_gtk_layer_shell_selector() {
        eprintln!(
            "[capture_overlay] Using ApexShot GTK layer-shell crosshair selector on wlroots compositor"
        );
        return capture_crosshair_via_gtk_layer_shell_wlroots();
    }

    let path = capture_crosshair_file_via_cpp()?;
    let capture = load_capture_data_from_path(&path);
    let _ = std::fs::remove_file(&path);
    capture.map(AreaCaptureResult::Captured)
}

/// Capture the last selected area again, with no selector. `None` when there is
/// none, its display is gone, or the desktop's own portal picks areas and never
/// says where.
pub fn capture_previous_area_file_via_cpp() -> Result<Option<PathBuf>, SelectionError> {
    if requires_portal_still_capture() {
        return Ok(None);
    }
    let Some(previous) = previous_area_path()
        .as_deref()
        .and_then(read_previous_area)
    else {
        return Ok(None);
    };

    // An area is only meaningful to the kind of selector that picked it.
    let layer_shell = should_use_gtk_layer_shell_selector();
    let area = match previous {
        PreviousArea::Display {
            connector,
            display,
            area,
        } if layer_shell => {
            return capture_display_area_via_wlroots(&connector, display, area);
        }
        PreviousArea::Desktop(area) if !layer_shell => area,
        _ => return Ok(None),
    };

    let config = crate::config::load_config().sanitized();
    let args = build_previous_area_args(&config, area);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_capture_binary(&args, None)?;

    match output.status.code() {
        Some(0) => parse_capture_screen_json(&String::from_utf8_lossy(&output.stdout)).map(Some),
        Some(code) if code == OverlayExitCode::RegionUnavailable as i32 => Ok(None),
        Some(1) | None => Err(SelectionError::Cancelled),
        Some(code) if code == OverlayExitCode::ForwardedToExistingOverlay as i32 => {
            Err(SelectionError::Cancelled)
        }
        Some(code) => Err(overlay_exit_error(
            "--capture-region",
            code,
            &String::from_utf8_lossy(&output.stderr),
        )),
    }
}

/// [`capture_previous_area_file_via_cpp`], loaded.
pub fn capture_previous_area_via_cpp() -> Result<Option<CaptureData>, SelectionError> {
    let Some(path) = capture_previous_area_file_via_cpp()? else {
        return Ok(None);
    };
    let capture = load_capture_data_from_path(&path);
    let _ = std::fs::remove_file(&path);
    capture.map(Some)
}
