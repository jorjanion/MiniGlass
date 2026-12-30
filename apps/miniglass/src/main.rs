#![cfg_attr(not(test), windows_subsystem = "windows")]

mod color_picker;
mod desktop_menu;
mod event_dispatch;
mod host_window;
mod ipc;
mod onboarding;
mod settings_ui;
mod theme_runtime;
mod tiling_overlay;
mod tray;

use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{CloseHandle, POINT};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DeregisterShellHookWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow,
    MsgWaitForMultipleObjects, PeekMessageW, RegisterShellHookWindow,
    RegisterWindowMessageW, SetWindowLongPtrW, TranslateMessage, GWLP_USERDATA, MSG, PM_NOREMOVE,
    PM_REMOVE, QS_ALLINPUT, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DPICHANGED, WM_DROPFILES,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER,
};

use miniglass_battery::BatteryEngine;
use miniglass_core::config::TodoItem;
use miniglass_core::{
    enable_per_monitor_dpi_v2, enforce_native_taskbars_hidden, ensure_taskbar_recovered_on_startup,
    enumerate_monitors, evaluate_battery_policy, hide_native_taskbar, is_system_audio_playing,
    query_fullscreen_report, query_smtc_snapshot, query_system_battery_status,
    query_virtual_desktops, query_windows_apps_use_light_theme, remove_all_reserved_appbars,
    restore_native_taskbar, set_default_audio_output_device, smtc_snapshot_revision,
    AudioSpectrumService, BatterySnapshot, ConnectivityService, DiagnosticsSnapshot,
    DockWidgetKind, FocusModeState, FullscreenReport, MiniGlassConfig, MonitorInfo,
    NotificationService, NotificationsSnapshot, TelemetryCollector,
    VirtualDesktopSnapshot, WidgetInstanceConfig,
};
use miniglass_dock::{DockController, FocusAction, NotificationAction};
use miniglass_launcher::quick_actions::is_protected_system_process;
use miniglass_launcher::win_hook::WinHotkeyGuard;
use miniglass_launcher::{LauncherController, LauncherQuickCommand};
use miniglass_render::{
    capture_shared_desktop_backdrop, is_device_lost_hresult, DesktopDuplicator, DuplicationConfig,
    DuplicationStatus, GlassMenuTheme, RenderDevice, SharedBackdrop,
};
use miniglass_screensaver::ScreensaverController;
use miniglass_updater::{apply_update_if_safe, UpdateOutcome};
use miniglass_wallpaper::{ThemeSyncState, WallpaperController};
use miniglass_widgets::{next_unique_widget_id, WidgetsController};

use crate::color_picker::{ColorPickerEvent, ColorPickerOverlay, RgbColor};
use crate::desktop_menu::{
    show_context_menu_for_trigger, ContextMenuTrigger, DesktopContextHookGuard, DesktopMenuOutcome,
};
use crate::event_dispatch::{
    apply_config_changes, apply_tray_command, handle_dock_events, handle_launcher_action,
    handle_settings_event, handle_widget_events, spawn_update_check, sync_launcher_open_windows,
    AppContext, BgUpdateMsg, DockEventExtras,
};
use crate::host_window::{
    create_hidden_host_window, sync_tiling_hotkeys, HostEvent, WinEventHookGuard,
    WINDOW_MOVESIZE_ACTIVE, WIN_GEOMETRY_DIRTY,
};
use crate::ipc::{
    acquire_single_instance_mutex, current_desktop_name, handle_cli_flags, init_logging,
    install_panic_hook, show_fatal_error,
};
use crate::onboarding::{OnboardingEvent, OnboardingWindow};
use crate::settings_ui::{SettingsEvent, SettingsWindow};
use crate::theme_runtime::{
    apply_clean_backdrops, current_local_hour, custom_theme_file_stamp, native_wallpaper_signature,
    refresh_backdrops_if_changed, resolve_accent, resolve_frame_theme_and_battery,
    schedule_backdrop_refresh, CustomThemeCache, ThemeAnimator,
};
use crate::tiling_overlay::{TilingEvent, TilingOverlay};
use crate::tray::TrayIcon;

const DISPLAY_CHANGE_DEBOUNCE: Duration = Duration::from_millis(600);

fn main() {
    let mut acquired_mutex = false;
    if let Err(err) = run_app(&mut acquired_mutex) {
        if acquired_mutex {
            remove_all_reserved_appbars();
            restore_native_taskbar();
        }
        let msg = format!("MiniGlass failed to start:\n\n{err:#}");
        tracing::error!("{msg}");
        show_fatal_error(&msg);
        miniglass_render::clear_d2d_resource_caches();
        miniglass_core::clear_audio_endpoint_cache();
        std::process::exit(1);
    }
}

fn run_app(acquired_mutex: &mut bool) -> Result<()> {
    let boot_t0 = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    if handle_cli_flags(&args)? {
        return Ok(());
    }

    enable_per_monitor_dpi_v2();

    // Desktop-scoped single-instance check; if already running on this desktop, open Settings
    let Some(_instance_mutex) = acquire_single_instance_mutex(acquired_mutex)? else {
        return Ok(());
    };

    // Guarantee crash logging and native taskbar restoration on any panic
    // (installed only after acquiring the single-instance mutex).
    install_panic_hook();

    init_logging(&MiniGlassConfig::config_dir());

    let cfg_path = MiniGlassConfig::default_config_path();
    let mut cfg = MiniGlassConfig::load_or_default(&cfg_path);
    ensure_taskbar_recovered_on_startup(cfg.taskbar.hide_native);
    if cfg.taskbar.hide_native {
        hide_native_taskbar();
    }

    let shutdown_cfg = Arc::new(Mutex::new(cfg.clone()));
    let wm_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let wm_shell_hook = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
    let (host_tx, host_rx) = mpsc::channel::<HostEvent>();
    let (host_hwnd, host_state_box) = create_hidden_host_window(
        host_tx,
        wm_taskbar_created,
        wm_shell_hook,
        cfg_path.clone(),
        shutdown_cfg.clone(),
    )?;
    let host_hwnd_raw = host_hwnd.0 as isize;
    unsafe {
        let _ = AddClipboardFormatListener(host_hwnd);
        let _ = RegisterShellHookWindow(host_hwnd);
    }
    let mut tray = TrayIcon::new(host_hwnd);

    let mut device = RenderDevice::new()?;
    let mut monitors = enumerate_monitors();

    // Bring up visible desktop surfaces (Dock, Wallpaper, Widgets, Hotkeys) first so boot feels instant.
    let mut dock = DockController::new(device.clone());
    if dock.sync_monitors(&cfg, &monitors)? {
        monitors = enumerate_monitors();
    }
    if cfg.taskbar.hide_native {
        enforce_native_taskbars_hidden();
    }

    let mut launcher = LauncherController::new(device.clone());
    let (win_tx, win_rx) = mpsc::channel::<()>();
    let hotkey_guard = WinHotkeyGuard::install(cfg.launcher.hotkey_mode, win_tx)?;
    hotkey_guard.set_wake_hwnd(host_hwnd_raw);
    hotkey_guard.set_enabled(cfg.launcher.enabled, cfg.launcher.hotkey_mode);
    hotkey_guard.set_screenclip_fallback(cfg.taskbar.hide_native);

    let (desktop_menu_tx, desktop_menu_rx) = mpsc::channel::<ContextMenuTrigger>();
    let desktop_hook = DesktopContextHookGuard::install(
        cfg.context_menu.desktop_enabled,
        cfg.context_menu.scope,
        host_hwnd,
        desktop_menu_tx,
    )?;

    let mut widgets = WidgetsController::new(device.clone());
    widgets.sync_widgets(&cfg, &monitors)?;

    let mut wallpaper = WallpaperController::new(device.clone());
    wallpaper.sync_monitors(&cfg, &monitors)?;

    let mut screensaver = ScreensaverController::new(device.clone());
    let mut settings = SettingsWindow::new(device.clone());
    let mut onboarding = OnboardingWindow::new(device.clone());
    let mut color_picker = ColorPickerOverlay::new(device.clone());
    let mut tiling_overlay = TilingOverlay::new(device.clone());
    let mut tiling_hotkeys_registered = false;
    sync_tiling_hotkeys(host_hwnd, cfg.tiling.enabled, &mut tiling_hotkeys_registered);
    let _ = apply_clean_backdrops(
        &cfg,
        &device,
        &monitors,
        &wallpaper,
        &mut dock,
        &mut widgets,
        &mut settings,
        &mut onboarding,
        &mut tiling_overlay,
    );

    // Initialize slower background polling services after desktop surfaces are ready.
    let mut telemetry = TelemetryCollector::new(cfg.enable_nvidia_nvml);
    let mut hw = telemetry.sample();
    let mut media = query_smtc_snapshot(cfg.widgets.enabled || cfg.dock.enabled);
    let mut battery_engine: Option<BatteryEngine> = if cfg.battery.enabled {
        Some(BatteryEngine::start(cfg.battery.clone()))
    } else {
        None
    };
    let mut battery_snap = battery_engine
        .as_ref()
        .map(BatteryEngine::snapshot)
        .unwrap_or_default();
    let mut last_battery_rev = battery_snap.revision;
    let connectivity_svc = ConnectivityService::start();
    let mut connectivity_snap = connectivity_svc.snapshot();
    let mut last_connectivity_rev = connectivity_snap.revision;
    let mut last_connectivity_popup_open = false;

    let audio_spectrum_svc = AudioSpectrumService::new();
    audio_spectrum_svc.set_enabled(cfg.enable_audio_visualizer);
    let mut audio_spectrum_was_active = false;

    let notifications_svc = NotificationService::new();
    notifications_svc.set_enabled(has_visible_dock_widget(
        &cfg,
        &monitors,
        DockWidgetKind::Notifications,
    ));
    let mut last_notifications_snap = NotificationsSnapshot::default();

    let mut last_virtual_desktops =
        if has_visible_dock_widget(&cfg, &monitors, DockWidgetKind::VirtualDesktops) {
            let snap = query_virtual_desktops();
            dock.set_virtual_desktops(snap.clone());
            snap
        } else {
            VirtualDesktopSnapshot::default()
        };

    let mut focus_state = FocusModeState::new(cfg.focus.to_durations());
    let mut last_focus_tick = Instant::now();
    let mut last_focus_display_sig = focus_display_signature(&focus_state);
    dock.set_focus_state(focus_state.clone());
    widgets.set_focus_dimming(cfg.focus.dim_secondary_widgets && focus_state.is_focusing());

    let mut desktop_dup: Option<DesktopDuplicator> = if cfg.live_refraction_enabled {
        Some(DesktopDuplicator::new(
            device.clone(),
            live_refraction_dup_config(),
        ))
    } else {
        None
    };
    let mut live_refraction_had_frames = false;

    let mut fps_tracker = FpsTracker::new();
    let mut device_lost_recoveries: u32 = 0;

    dock.refresh_running_windows();
    dock.refresh_desktop_window_presence(&cfg);
    let win_event_hook = WinEventHookGuard::install();
    win_event_hook.set_wake_hwnd(host_hwnd_raw);

    if let Ok(exe_path) = std::env::current_exe() {
        let exe_str = exe_path.to_string_lossy().into_owned();
        let _ = std::thread::Builder::new()
            .name("miniglass-autostart-migrate".into())
            .spawn(move || {
                miniglass_core::autostart::migrate_legacy_autostart_if_needed(&exe_str);
            });
    }
    tracing::info!(
        "MiniGlass started: desktop={}, monitors={}, hide_native={}, fullscreen_at_boot={}",
        current_desktop_name(),
        monitors.len(),
        cfg.taskbar.hide_native,
        query_fullscreen_report().is_any_fullscreen()
    );

    if args.iter().any(|a| a == "--settings") {
        let _ = settings.open(&monitors);
    }
    if args.iter().any(|a| a == "--screensaver") {
        let _ = screensaver.trigger_preview(&cfg, &monitors);
    } else if !cfg.onboarding_completed {
        let _ = onboarding.open(&monitors);
    }

    let mut quick_timer: Option<QuickTimer> = None;

    let (upd_tx, upd_rx) = mpsc::channel::<BgUpdateMsg>();
    let update_check_in_progress = Arc::new(AtomicBool::new(false));
    let mut pending_update: Option<(String, PathBuf)> = None;
    let mut next_update_apply_retry: Option<Instant> = None;
    let mut next_update_check = Instant::now() + Duration::from_secs(15);

    tracing::info!("MiniGlass startup ready in {} ms", boot_t0.elapsed().as_millis());
    let start_time = Instant::now();
    let mut last_frame = Instant::now();
    let mut last_2s = Instant::now();
    let mut last_windows_check = Instant::now();
    let mut last_fullscreen_check = Instant::now();
    let mut last_tray_menu_closed = Instant::now() - Duration::from_secs(10);
    let mut last_hide_native = cfg.taskbar.hide_native;
    let mut windows_light_theme = query_windows_apps_use_light_theme();
    let mut sys_battery = query_system_battery_status();
    let mut custom_theme_cache: CustomThemeCache = None;
    let (init_tokens, _) = resolve_frame_theme_and_battery(
        &cfg,
        current_local_hour(),
        windows_light_theme,
        sys_battery,
        &mut custom_theme_cache,
    );
    let init_accent = resolve_accent(&cfg, &init_tokens, &wallpaper);
    let mut theme_anim = ThemeAnimator::new(init_tokens, init_accent);
    let mut fullscreen_report: FullscreenReport = query_fullscreen_report();
    let mut was_fullscreen_for_update = fullscreen_report.is_any_fullscreen();
    let mut last_wp_sync_state = wallpaper.sync_status();
    let mut last_smtc_rev = smtc_snapshot_revision();
    let mut last_telemetry_rev = telemetry.revision();
    let mut last_clock_sig = current_clock_signature(cfg.dock.clock_24h, cfg.dock.clock_show_seconds);
    let mut last_fg_hwnd = unsafe { GetForegroundWindow().0 as isize };
    let mut last_cursor_screen: Option<[i32; 2]> = None;
    let mut last_alarm_badge: Option<String> = None;
    let mut audio_playing = false;
    let mut pending_backdrop_refreshes: Vec<Instant> = Vec::new();
    let mut pending_display_change: Option<Instant> = None;
    let mut power_suspended = false;
    let mut last_native_wp_sig = native_wallpaper_signature();
    let mut last_backdrop_cfg_key = (
        cfg.wallpaper.enabled,
        cfg.theme,
        cfg.wallpaper.pack_mode,
        cfg.wallpaper.folder_path.clone(),
    );
    let mut settings_was_open = settings.is_open();
    if settings_was_open {
        settings.set_diagnostics(DiagnosticsSnapshot::capture(
            fps_tracker.fps(),
            cfg.launcher.enabled,
            cfg.context_menu.desktop_enabled
                && !fullscreen_report.is_any_fullscreen()
                && !screensaver.is_active(),
            device_lost_recoveries,
        ));
    }
    let mut needs_redraw = true;
    let mut running = true;
    macro_rules! app_ctx {
        () => {
            AppContext {
                device: &device,
                cfg: &mut cfg,
                cfg_path: &cfg_path,
                monitors: &mut monitors,
                last_hide_native: &mut last_hide_native,
                last_backdrop_cfg_key: &mut last_backdrop_cfg_key,
                pending_backdrop_refreshes: &mut pending_backdrop_refreshes,
                custom_theme_cache: &mut custom_theme_cache,
                hotkey_guard: &hotkey_guard,
                desktop_hook: &desktop_hook,
                dock: &mut dock,
                launcher: &mut launcher,
                widgets: &mut widgets,
                wallpaper: &mut wallpaper,
                screensaver: &mut screensaver,
                settings: &mut settings,
                onboarding: &mut onboarding,
                tiling_overlay: &mut tiling_overlay,
                battery_engine: &mut battery_engine,
                battery_snap: &mut battery_snap,
                last_battery_rev: &mut last_battery_rev,
                upd_tx: &upd_tx,
                wake_hwnd_raw: host_hwnd_raw,
                update_check_in_progress: &update_check_in_progress,
                running: &mut running,
            }
        };
    }


    while running {
        let now = Instant::now();
        let dt = (now - last_frame).as_secs_f32().clamp(0.001, 0.05);
        last_frame = now;
        let elapsed = (now - start_time).as_secs_f32();

        // Drain Win32 window messages
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                    running = false;
                    break;
                }
                let hwnd_raw = msg.hwnd.0 as isize;
                let lx = (msg.lParam.0 & 0xFFFF) as i16 as i32;
                let ly = ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32;
                let wheel = ((msg.wParam.0 >> 16) & 0xFFFF) as i16;

                if msg.hwnd != host_hwnd && msg.message == WM_DPICHANGED {
                    let next_monitors = enumerate_monitors();
                    if !next_monitors.is_empty() {
                        monitors = next_monitors;
                        if dock.sync_monitors(&cfg, &monitors).unwrap_or(false) {
                            let refreshed = enumerate_monitors();
                            if !refreshed.is_empty() {
                                monitors = refreshed;
                            }
                        }
                        let _ = widgets.sync_widgets(&cfg, &monitors);
                        let _ = wallpaper.sync_monitors(&cfg, &monitors);
                        if !power_suspended && cfg.taskbar.hide_native {
                            enforce_native_taskbars_hidden();
                        }
                        needs_redraw = true;
                    }
                } else if color_picker.owns_hwnd(hwnd_raw) {
                    if msg.message == WM_CLOSE {
                        color_picker.close();
                        needs_redraw = true;
                        continue;
                    }
                    match msg.message {
                        WM_MOUSEMOVE => {
                            color_picker.on_mouse_move(lx, ly, &monitors);
                            if color_picker.is_dirty() {
                                needs_redraw = true;
                            }
                        }
                        WM_LBUTTONDOWN => {
                            if let ColorPickerEvent::CopiedHex(hex) = color_picker.on_left_click() {
                                settings.status_banner = format!("Copied {hex}");
                                tracing::info!("Color Picker copied HEX {hex}");
                            }
                            needs_redraw = true;
                        }
                        WM_RBUTTONDOWN => {
                            if let ColorPickerEvent::CopiedRgb(rgb) = color_picker.on_right_click()
                            {
                                settings.status_banner = format!("Copied {rgb}");
                                tracing::info!("Color Picker copied RGB {rgb}");
                            }
                            needs_redraw = true;
                        }
                        WM_KEYDOWN => {
                            let ev = color_picker.on_key_down(msg.wParam.0 as u32);
                            if !matches!(ev, ColorPickerEvent::None) {
                                needs_redraw = true;
                            }
                        }
                        _ => {}
                    }
                } else if onboarding.owns_hwnd(hwnd_raw) {
                    if msg.message == WM_CLOSE {
                        cfg.onboarding_completed = true;
                        let _ = cfg.save(&cfg_path);
                        onboarding.close();
                        needs_redraw = true;
                        continue;
                    }
                    let ev = match msg.message {
                        WM_MOUSEMOVE => onboarding.on_mouse_move(lx, ly, &mut cfg),
                        WM_LBUTTONDOWN => onboarding.on_mouse_down(lx, ly, &mut cfg),
                        WM_LBUTTONUP | WM_CAPTURECHANGED => {
                            onboarding.on_mouse_up();
                            OnboardingEvent::None
                        }
                        WM_KEYDOWN => onboarding.on_key_down(msg.wParam.0 as u32, &mut cfg),
                        _ => OnboardingEvent::None,
                    };
                    if !matches!(ev, OnboardingEvent::None) {
                        custom_theme_cache = None;
                        if matches!(ev, OnboardingEvent::Completed | OnboardingEvent::Skipped) {
                            cfg.onboarding_completed = true;
                        }
                        apply_config_changes(
                            &cfg,
                            &cfg_path,
                            &mut monitors,
                            &mut last_hide_native,
                            &hotkey_guard,
                            &desktop_hook,
                            &mut dock,
                            &mut widgets,
                            &mut wallpaper,
                            &mut battery_engine,
                            fullscreen_report.is_any_fullscreen(),
                        );
                        let next_backdrop_cfg_key = (
                            cfg.wallpaper.enabled,
                            cfg.theme,
                            cfg.wallpaper.pack_mode,
                            cfg.wallpaper.folder_path.clone(),
                        );
                        if next_backdrop_cfg_key != last_backdrop_cfg_key {
                            last_backdrop_cfg_key = next_backdrop_cfg_key;
                            if !apply_clean_backdrops(
                                &cfg,
                                &device,
                                &monitors,
                                &wallpaper,
                                &mut dock,
                                &mut widgets,
                                &mut settings,
                                &mut onboarding,
                                &mut tiling_overlay,
                            ) && !cfg.wallpaper.enabled
                            {
                                schedule_backdrop_refresh(&mut pending_backdrop_refreshes, now, false);
                            }
                        }
                        needs_redraw = true;
                    } else if onboarding.is_dirty()
                        || matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN)
                    {
                        tracing::debug!("Onboarding wizard step={:?}", onboarding.step());
                        needs_redraw = true;
                    }
                } else if screensaver.owns_hwnd(hwnd_raw) {
                    if msg.message == WM_CLOSE {
                        screensaver.wake_up();
                        needs_redraw = true;
                        continue;
                    }
                    screensaver.handle_input(msg.message, lx, ly);
                    needs_redraw = true;
                } else if settings.owns_hwnd(hwnd_raw) && msg.message == WM_CLOSE {
                    settings.close();
                    needs_redraw = true;
                    continue;
                } else if settings.owns_hwnd(hwnd_raw)
                    && matches!(
                        msg.message,
                        WM_LBUTTONDOWN
                            | WM_LBUTTONUP
                            | WM_MOUSEMOVE
                            | WM_MOUSEWHEEL
                            | WM_CAPTURECHANGED
                    )
                {
                    let mut settings_redraw = msg.message != WM_MOUSEMOVE;
                    if msg.message == WM_MOUSEWHEEL {
                        settings.handle_mouse_wheel(wheel);
                    } else {
                        let ev = settings.handle_mouse(msg.message, lx, ly, &mut cfg, &monitors);
                        if !matches!(ev, SettingsEvent::None) || settings.is_dirty() {
                            settings_redraw = true;
                        }
                        handle_settings_event(&mut app_ctx!(), ev, now, fullscreen_report.is_any_fullscreen());
                    }
                    if settings_redraw {
                        needs_redraw = true;
                    }
                } else if settings.owns_hwnd(hwnd_raw) && msg.message == WM_KEYDOWN {
                    let _ = TranslateMessage(&msg);
                    let ev = settings.handle_key(msg.wParam.0 as u16, &mut cfg);
                    handle_settings_event(&mut app_ctx!(), ev, now, fullscreen_report.is_any_fullscreen());
                    needs_redraw = true;
                    let _ = DispatchMessageW(&msg);
                    continue;
                } else if settings.owns_hwnd(hwnd_raw) && msg.message == WM_CHAR {
                    if let Some(ch) = char::from_u32(msg.wParam.0 as u32) {
                        let ev = settings.handle_char(ch, &mut cfg);
                        handle_settings_event(&mut app_ctx!(), ev, now, fullscreen_report.is_any_fullscreen());
                    }
                    needs_redraw = true;
                } else if launcher.hwnd_raw() == Some(hwnd_raw) {
                    if msg.message == WM_CLOSE {
                        launcher.close();
                        needs_redraw = true;
                        continue;
                    }
                    match msg.message {
                        WM_CHAR => {
                            if let Some(ch) = char::from_u32(msg.wParam.0 as u32) {
                                launcher.handle_char(ch);
                                needs_redraw = true;
                            }
                        }
                        WM_KEYDOWN => {
                            let act = launcher.handle_key(msg.wParam.0 as u16, &cfg);
                            handle_launcher_action(&mut app_ctx!(), act, now);
                            needs_redraw = true;
                        }
                        WM_MOUSEWHEEL => {
                            launcher.handle_mouse_wheel(wheel);
                            needs_redraw = true;
                        }
                        WM_TIMER => {
                            if launcher.handle_timer(msg.wParam.0) {
                                needs_redraw = true;
                            }
                        }
                        WM_MOUSEMOVE => {
                            let _ = launcher.handle_mouse(msg.message, lx, ly, &cfg);
                            needs_redraw = true;
                        }
                        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => {
                            let act = launcher.handle_mouse(msg.message, lx, ly, &cfg);
                            handle_launcher_action(&mut app_ctx!(), act, now);
                            needs_redraw = true;
                        }
                        _ => {}
                    }
                } else if widgets.owns_hwnd(hwnd_raw) && msg.message == WM_CLOSE {
                    continue;
                } else if widgets.owns_hwnd(hwnd_raw)
                    && msg.message == WM_ACTIVATE
                    && (msg.wParam.0 & 0xFFFF) == 0
                {
                    widgets.handle_focus_lost(hwnd_raw, &cfg);
                    needs_redraw = true;
                } else if widgets.owns_hwnd(hwnd_raw)
                    && matches!(
                        msg.message,
                        WM_LBUTTONDOWN
                            | WM_LBUTTONUP
                            | WM_MOUSEMOVE
                            | WM_MOUSEWHEEL
                            | WM_RBUTTONUP
                            | WM_CAPTURECHANGED
                    )
                {
                    if msg.message == WM_MOUSEWHEEL {
                        widgets.handle_mouse_wheel(hwnd_raw, wheel, &cfg);
                    } else {
                        if matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONUP) {
                            dock.close_all_popups();
                        }
                        let widget_events = widgets.handle_mouse_with_events(
                            hwnd_raw,
                            msg.message,
                            lx,
                            ly,
                            &mut cfg,
                            &monitors,
                        );
                        handle_widget_events(&mut app_ctx!(), widget_events);
                        if widgets.config_dirty {
                            widgets.config_dirty = false;
                            let _ = cfg.save(&cfg_path);
                        }
                    }
                    needs_redraw = true;
                } else if widgets.owns_hwnd(hwnd_raw) && matches!(msg.message, WM_CHAR | WM_KEYDOWN) {
                    match msg.message {
                        WM_CHAR => {
                            if let Some(ch) = char::from_u32(msg.wParam.0 as u32) {
                                widgets.handle_char(ch, &mut cfg);
                            }
                        }
                        WM_KEYDOWN => {
                            widgets.handle_key(msg.wParam.0 as u16, &mut cfg);
                        }
                        _ => {}
                    }
                    if widgets.config_dirty {
                        widgets.config_dirty = false;
                        let _ = cfg.save(&cfg_path);
                    }
                    needs_redraw = true;
                } else if dock.owns_hwnd(hwnd_raw)
                    && msg.message == WM_ACTIVATE
                    && (msg.wParam.0 & 0xFFFF) == 0
                {
                    dock.handle_flyout_deactivate(hwnd_raw);
                    needs_redraw = true;
                } else if dock.owns_hwnd(hwnd_raw) && matches!(msg.message, WM_KEYDOWN | WM_CHAR) {
                    let (handled, events) = match msg.message {
                        WM_KEYDOWN => dock.handle_flyout_key(hwnd_raw, msg.wParam.0 as u16),
                        WM_CHAR => char::from_u32(msg.wParam.0 as u32)
                            .map(|ch| dock.handle_flyout_char(hwnd_raw, ch))
                            .unwrap_or((false, Vec::new())),
                        _ => (false, Vec::new()),
                    };
                    for ev in events {
                        if miniglass_dock::apply_dock_event(&mut cfg, &ev) {
                            let _ = cfg.save(&cfg_path);
                        }
                    }
                    if handled {
                        needs_redraw = true;
                    }
                } else if dock.owns_hwnd(hwnd_raw) && msg.message == WM_DROPFILES {
                    let dropped = dock.handle_drop_files(hwnd_raw, msg.wParam.0 as isize, &cfg);
                    let pending = dock.take_pending_events();
                    let had_events = !pending.is_empty();
                    if had_events {
                        handle_dock_events(
                            &mut app_ctx!(),
                            pending,
                            now,
                            &mut DockEventExtras {
                                tray: &tray,
                                theme_anim: &theme_anim,
                                last_tray_menu_closed: &mut last_tray_menu_closed,
                                connectivity_svc: &connectivity_svc,
                                any_fullscreen: fullscreen_report.is_any_fullscreen(),
                            },
                        );
                    }
                    if dropped || had_events {
                        needs_redraw = true;
                    }
                } else if dock.owns_hwnd(hwnd_raw)
                    && matches!(
                        msg.message,
                        WM_LBUTTONDOWN
                            | WM_LBUTTONUP
                            | WM_RBUTTONUP
                            | WM_MOUSEMOVE
                            | WM_MOUSEWHEEL
                            | WM_CAPTURECHANGED
                    )
                {
                    let events = dock.handle_mouse_input(hwnd_raw, msg.message, lx, ly, wheel);
                    handle_dock_events(
                        &mut app_ctx!(),
                        events,
                        now,
                        &mut DockEventExtras {
                            tray: &tray,
                            theme_anim: &theme_anim,
                            last_tray_menu_closed: &mut last_tray_menu_closed,
                            connectivity_svc: &connectivity_svc,
                            any_fullscreen: fullscreen_report.is_any_fullscreen(),
                        },
                    );
                    needs_redraw = true;
                }

                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }

        if dock.poll_outside_dismiss() {
            needs_redraw = true;
        }

        // Process host window events (covers BOTH posted and sent Win32 messages!)
        while let Ok(hev) = host_rx.try_recv() {
            match hev {
                HostEvent::TaskbarCreated => {
                    tray.readd();
                    if cfg.taskbar.hide_native {
                        hide_native_taskbar();
                    }
                }
                HostEvent::OpenSettings => {
                    let _ = settings.open(&monitors);
                    needs_redraw = true;
                }
                HostEvent::PowerSuspend => {
                    power_suspended = true;
                    pending_display_change = None;
                    remove_all_reserved_appbars();
                }
                HostEvent::DisplayChanged => {
                    power_suspended = false;
                    pending_display_change = Some(Instant::now() + DISPLAY_CHANGE_DEBOUNCE);
                    needs_redraw = true;
                }
                HostEvent::WorkAreaChanged => {
                    if !power_suspended && pending_display_change.is_none() {
                        let live = enumerate_monitors();
                        if !live.is_empty() {
                            monitors = live;
                            if dock.reconcile_work_areas(&cfg, &monitors) {
                                needs_redraw = true;
                            }
                            if cfg.taskbar.hide_native {
                                enforce_native_taskbars_hidden();
                            }
                        }
                    }
                }
                HostEvent::WallpaperChanged => {
                    schedule_backdrop_refresh(&mut pending_backdrop_refreshes, Instant::now(), true);
                }
                HostEvent::ClipboardUpdated => {
                    if cfg.launcher.enable_clipboard_history {
                        if let Some(text) = miniglass_core::read_clipboard_text_safe() {
                            launcher.push_clipboard_text(text, &cfg.launcher);
                            if launcher.is_open() {
                                needs_redraw = true;
                            }
                        }
                    }
                }
                HostEvent::WindowFlashing(hwnd_raw) => {
                    dock.mark_window_flashing(hwnd_raw, true);
                    if miniglass_dock::is_uac_prompt_window(hwnd_raw) {
                        miniglass_dock::focus_window_restore(hwnd_raw);
                    }
                    needs_redraw = true;
                }
                HostEvent::ThemeSettingChanged => {
                    let next_light = query_windows_apps_use_light_theme();
                    if next_light != windows_light_theme {
                        windows_light_theme = next_light;
                        needs_redraw = true;
                    }
                }
                HostEvent::PowerStatusChanged => {
                    let next_bat = query_system_battery_status();
                    if next_bat != sys_battery {
                        sys_battery = next_bat;
                        needs_redraw = true;
                    }
                }
                HostEvent::TilingArrow(dir) => {
                    if cfg.tiling.enabled
                        && !screensaver.is_active()
                        && !fullscreen_report.is_any_fullscreen()
                    {
                        let tev = tiling_overlay.snap_foreground_by_arrow(dir, &cfg, &monitors);
                        if matches!(tev, TilingEvent::Snapped { .. }) {
                            dock.refresh_desktop_window_presence(&cfg);
                        }
                        if !matches!(tev, TilingEvent::None) {
                            needs_redraw = true;
                        }
                    }
                }
                HostEvent::TrayClick(event) => {
                    tracing::info!("Tray callback event=0x{:x}", event);
                    if last_tray_menu_closed.elapsed() >= Duration::from_millis(180) {
                        let menu_theme = GlassMenuTheme {
                            tokens: theme_anim.tokens.clone(),
                            accent: theme_anim.accent,
                            opacity: cfg.glass.effective_popups(),
                        };
                        if let Some(cmd) = tray.show_context_menu(
                            &device,
                            &menu_theme,
                            cfg.taskbar.hide_native,
                            cfg.widgets.edit_mode,
                            cfg.wallpaper.rotation_paused,
                            cfg.language,
                        ) {
                            apply_tray_command(&mut app_ctx!(), cmd, now);
                            if !cfg.battery.enabled && battery_snap.engine_running {
                                battery_snap = BatterySnapshot::default();
                                last_battery_rev = 0;
                            }
                            needs_redraw = true;
                        }
                        last_tray_menu_closed = Instant::now();
                    }
                }
            }
        }

        if !running {
            break;
        }

        desktop_hook.set_scope(cfg.context_menu.scope);
        desktop_hook.set_enabled(
            cfg.context_menu.desktop_enabled
                && !fullscreen_report.is_any_fullscreen()
                && !screensaver.is_active()
                && !color_picker.is_open(),
        );

        // Check Win-key solo trigger
        while win_rx.try_recv().is_ok() {
            if screensaver.is_active() {
                screensaver.wake_up();
            } else if color_picker.is_open() {
                color_picker.close();
            } else {
                sync_launcher_open_windows(&dock, &mut launcher);
                let _ = launcher.toggle(&cfg, None);
            }
            needs_redraw = true;
        }

        // Check Liquid Glass right-click menu trigger (desktop, explorer, or system-wide)
        while let Ok(trigger) = desktop_menu_rx.try_recv() {
            if !cfg.context_menu.desktop_enabled
                || fullscreen_report.is_any_fullscreen()
                || screensaver.is_active()
            {
                continue;
            }
            dock.close_all_popups();
            let menu_theme = GlassMenuTheme {
                tokens: theme_anim.tokens.clone(),
                accent: theme_anim.accent,
                opacity: cfg.glass.effective_context_menu(),
            };
            let anchor_px = trigger.anchor_px;
            match show_context_menu_for_trigger(&device, &menu_theme, &cfg, trigger) {
                DesktopMenuOutcome::None | DesktopMenuOutcome::HandledLocally => {}
                DesktopMenuOutcome::NextWallpaper => {
                    wallpaper.next_wallpaper();
                    if cfg.wallpaper.rotation_paused {
                        cfg.wallpaper.pinned_wallpaper = wallpaper
                            .current_wallpaper_path()
                            .map(miniglass_core::WallpaperConfig::wallpaper_key);
                        let _ = cfg.save(&cfg_path);
                    }
                }
                DesktopMenuOutcome::PrevWallpaper => {
                    wallpaper.prev_wallpaper();
                    if cfg.wallpaper.rotation_paused {
                        cfg.wallpaper.pinned_wallpaper = wallpaper
                            .current_wallpaper_path()
                            .map(miniglass_core::WallpaperConfig::wallpaper_key);
                        let _ = cfg.save(&cfg_path);
                    }
                }
                DesktopMenuOutcome::TogglePauseWallpaperRotation => {
                    cfg.wallpaper.rotation_paused = !cfg.wallpaper.rotation_paused;
                    cfg.wallpaper.pinned_wallpaper = if cfg.wallpaper.rotation_paused {
                        wallpaper
                            .current_wallpaper_path()
                            .map(miniglass_core::WallpaperConfig::wallpaper_key)
                    } else {
                        None
                    };
                    let _ = cfg.save(&cfg_path);
                }
                DesktopMenuOutcome::ExcludeCurrentWallpaper => {
                    if let Some(path) = wallpaper.current_wallpaper_path().map(Path::to_path_buf) {
                        cfg.wallpaper.set_wallpaper_excluded(&path, true);
                        let _ = wallpaper.sync_monitors(&cfg, &monitors);
                        let _ = cfg.save(&cfg_path);
                    }
                }
                DesktopMenuOutcome::ToggleWidgetEdit => {
                    cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                    let _ = dock.sync_monitors(&cfg, &monitors);
                    let _ = cfg.save(&cfg_path);
                }
                DesktopMenuOutcome::AddWidget(kind) => {
                    let (w, h) = kind.default_size();
                    let id = next_unique_widget_id(&cfg.widgets.instances);
                    let mon = monitors
                        .iter()
                        .find(|m| m.contains_point(anchor_px[0], anchor_px[1]))
                        .cloned()
                        .or_else(miniglass_core::cursor_monitor)
                        .or_else(|| monitors.first().cloned());
                    let (mon_id, cx, cy) = if let Some(m) = mon {
                        let scale = m.scale_factor.max(0.5);
                        let dx = ((anchor_px[0] - m.x) as f32 / scale).round() as i32;
                        let dy = ((anchor_px[1] - m.y) as f32 / scale).round() as i32;
                        let max_x = ((m.width as f32 / scale) as i32 - w - 12).max(12);
                        let max_y = ((m.height as f32 / scale) as i32 - h - 12).max(12);
                        (m.id, dx.clamp(12, max_x), dy.clamp(12, max_y))
                    } else {
                        (String::new(), 120, 120)
                    };
                    cfg.widgets.enabled = true;
                    cfg.widgets.instances.push(WidgetInstanceConfig {
                        id,
                        kind,
                        monitor_id: mon_id,
                        x: cx,
                        y: cy,
                        width: w,
                        height: h,
                        opacity: 1.0,
                        theme_override: None,
                        visible: true,
                    });
                    let _ = widgets.sync_widgets(&cfg, &monitors);
                    let _ = cfg.save(&cfg_path);
                }
                DesktopMenuOutcome::PreviewScreensaver => {
                    let _ = screensaver.trigger_preview(&cfg, &monitors);
                }
                DesktopMenuOutcome::SetTheme(t) => {
                    cfg.theme = t;
                    cfg.active_custom_theme = None;
                    custom_theme_cache = None;
                    let _ = wallpaper.sync_monitors(&cfg, &monitors);
                    refresh_backdrops_if_changed(
                        now,
                        &cfg,
                        &device,
                        &monitors,
                        &wallpaper,
                        &mut dock,
                        &mut widgets,
                        &mut settings,
                        &mut onboarding,
                        &mut tiling_overlay,
                        &mut last_backdrop_cfg_key,
                        &mut pending_backdrop_refreshes,
                    );
                    let _ = cfg.save(&cfg_path);
                }
                DesktopMenuOutcome::OpenSettings => {
                    let _ = settings.open(&monitors);
                }
                DesktopMenuOutcome::OpenColorPicker => {
                    if let Err(err) = color_picker.open(&monitors) {
                        tracing::warn!("Failed to open Color Picker from desktop menu: {err:#}");
                    }
                }
                DesktopMenuOutcome::ToggleFocusMode => {
                    focus_state.toggle_pause();
                    last_focus_display_sig = focus_display_signature(&focus_state);
                    dock.set_focus_state(focus_state.clone());
                    widgets.set_focus_dimming(
                        cfg.focus.dim_secondary_widgets && focus_state.is_focusing(),
                    );
                }
            }
            needs_redraw = true;
        }

        // Check background updater channel
        while let Ok(umsg) = upd_rx.try_recv() {
            match umsg {
                BgUpdateMsg::Checked(msg) => settings.status_banner = msg,
                BgUpdateMsg::Downloaded { version, pkg } => {
                    settings.status_banner = format!("Downloaded MiniGlass {version}");
                    pending_update = Some((version, pkg));
                    next_update_apply_retry = None;
                }
                BgUpdateMsg::Error(e) => settings.status_banner = format!("Update check: {e}"),
            }
            needs_redraw = true;
        }

        // Periodic update check + throttled deferred fullscreen retry
        if cfg.updater.enabled && Instant::now() >= next_update_check {
            next_update_check = Instant::now()
                + Duration::from_secs((cfg.updater.check_interval_minutes.max(15) * 60) as u64);
            spawn_update_check(
                cfg.updater.github_repo.clone(),
                upd_tx.clone(),
                host_hwnd_raw,
                update_check_in_progress.clone(),
            );
        }
        let is_fullscreen_now = fullscreen_report.is_any_fullscreen();
        if was_fullscreen_for_update && !is_fullscreen_now {
            next_update_apply_retry = None;
        }
        was_fullscreen_for_update = is_fullscreen_now;
        if let Some((ver, pkg)) = &pending_update {
            if cfg.updater.auto_install_silent
                && next_update_apply_retry.is_none_or(|due| now >= due)
            {
                if let Ok(UpdateOutcome::InstallingAndRestarting(_)) =
                    apply_update_if_safe(pkg, ver, cfg.updater.defer_in_fullscreen)
                {
                    break;
                }
                next_update_apply_retry = Some(now + Duration::from_secs(15));
            }
        }

        if wallpaper.poll_pending_loads() {
            needs_redraw = true;
        }
        if launcher.poll_apps_index() && launcher.is_open() {
            needs_redraw = true;
        }

        // Keep v2 background services synchronized with live configuration.
        sync_tiling_hotkeys(host_hwnd, cfg.tiling.enabled, &mut tiling_hotkeys_registered);
        if settings.take_open_onboarding_request() {
            let _ = onboarding.open(&monitors);
            needs_redraw = true;
        }
        while let Some(qcmd) = launcher.take_quick_command() {
            match qcmd {
                LauncherQuickCommand::StartTimer { secs, label } => {
                    let timer = QuickTimer::new(secs, label.clone(), now);
                    let badge = timer.badge(now);
                    quick_timer = Some(timer);
                    dock.active_alarm_label = badge.or_else(|| widgets.active_timer_badge());
                    last_alarm_badge = dock.active_alarm_label.clone();
                    settings.status_banner = format!(
                        "Timer started: {} ({})",
                        label,
                        format_quick_timer_clock(secs)
                    );
                    tracing::info!("Launcher started quick timer '{}' for {}s", label, secs);
                }
                LauncherQuickCommand::AddTodo(text) => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        let id = next_unique_todo_id(&cfg.widgets.todos);
                        cfg.widgets.todos.push(TodoItem {
                            id,
                            text: trimmed.to_string(),
                            done: false,
                            deadline: None,
                        });
                        let _ = cfg.save(&cfg_path);
                        settings.status_banner = format!("Added to-do: {trimmed}");
                        tracing::info!("Launcher added to-do item");
                    }
                }
                LauncherQuickCommand::SwitchAudioDevice(device_id) => {
                    if set_default_audio_output_device(&device_id) {
                        dock.refresh_audio();
                        settings.status_banner = "Switched default audio output".into();
                        tracing::info!("Launcher switched audio output device to {device_id}");
                    } else {
                        settings.status_banner = "Failed to switch audio output".into();
                        tracing::warn!("Launcher failed to switch audio device to {device_id}");
                    }
                }
                LauncherQuickCommand::KillProcess { pid, name } => {
                    if is_protected_system_process(&name, pid) {
                        tracing::warn!("Blocked termination of protected process {name} (PID {pid})");
                    } else if terminate_process_by_pid(pid, &name) {
                        dock.refresh_running_windows();
                        dock.refresh_desktop_window_presence(&cfg);
                        settings.status_banner = format!("Ended process {name} (PID {pid})");
                        tracing::info!("Launcher terminated process {name} (PID {pid})");
                    } else {
                        settings.status_banner = format!("Could not end {name} (PID {pid})");
                        tracing::warn!("Launcher failed to terminate {name} (PID {pid})");
                    }
                }
                LauncherQuickCommand::OpenColorPicker => {
                    dock.close_all_popups();
                    let accent_rgb = RgbColor::new(
                        (theme_anim.accent[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (theme_anim.accent[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (theme_anim.accent[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                    );
                    tracing::debug!("Opening Color Picker (active accent {})", accent_rgb.format_hex());
                    if let Err(err) = color_picker.open(&monitors) {
                        tracing::warn!("Failed to open Color Picker overlay: {err:#}");
                    }
                }
                LauncherQuickCommand::ToggleFocusMode => {
                    focus_state.toggle_pause();
                    last_focus_display_sig = focus_display_signature(&focus_state);
                    dock.set_focus_state(focus_state.clone());
                    widgets.set_focus_dimming(
                        cfg.focus.dim_secondary_widgets && focus_state.is_focusing(),
                    );
                }
            }
            needs_redraw = true;
        }
        if audio_spectrum_svc.is_enabled() != cfg.enable_audio_visualizer {
            audio_spectrum_svc.set_enabled(cfg.enable_audio_visualizer);
        }
        let want_notifications =
            has_visible_dock_widget(&cfg, &monitors, DockWidgetKind::Notifications);
        notifications_svc.set_enabled(want_notifications);
        let desired_focus_durations = cfg.focus.to_durations();
        if focus_state.durations() != desired_focus_durations {
            focus_state.set_durations(desired_focus_durations);
        }
        if cfg.live_refraction_enabled && desktop_dup.is_none() {
            desktop_dup = Some(DesktopDuplicator::new(
                device.clone(),
                live_refraction_dup_config(),
            ));
            live_refraction_had_frames = false;
        } else if !cfg.live_refraction_enabled && desktop_dup.is_some() {
            desktop_dup = None;
            live_refraction_had_frames = false;
            let _ = apply_clean_backdrops(
                &cfg,
                &device,
                &monitors,
                &wallpaper,
                &mut dock,
                &mut widgets,
                &mut settings,
                &mut onboarding,
                &mut tiling_overlay,
            );
            needs_redraw = true;
        }

        // Process notification actions triggered from the dock Notifications flyout.
        let notif_actions = dock.take_notification_actions();
        if !notif_actions.is_empty() {
            for action in notif_actions {
                match action {
                    NotificationAction::Dismiss(id) => notifications_svc.dismiss_notification(id),
                    NotificationAction::ClearAll => notifications_svc.clear_all(),
                    NotificationAction::MarkAllRead => notifications_svc.mark_all_read(),
                }
            }
            let snap = notifications_svc.snapshot();
            if snap != last_notifications_snap {
                last_notifications_snap = snap.clone();
                dock.set_notifications_snapshot(snap);
            }
            needs_redraw = true;
        }

        // Process Pomodoro Focus Mode actions from the dock and advance wall-clock timer.
        let focus_actions = dock.take_focus_actions();
        let mut focus_changed = !focus_actions.is_empty();
        for action in focus_actions {
            match action {
                FocusAction::TogglePause => focus_state.toggle_pause(),
                FocusAction::Reset => focus_state.reset(),
                FocusAction::SkipPhase => focus_state.skip_phase(),
                FocusAction::StartWork => focus_state.start_work(),
            }
        }
        let focus_dt = now.saturating_duration_since(last_focus_tick);
        last_focus_tick = now;
        if focus_state.is_running() {
            if let Some(next_phase) = focus_state.tick(focus_dt) {
                focus_changed = true;
                tracing::info!("Focus Mode advanced to {:?}", next_phase);
                settings.status_banner = format!("Focus Mode: {:?}", next_phase);
            }
        }
        let next_focus_sig = focus_display_signature(&focus_state);
        if focus_changed || next_focus_sig != last_focus_display_sig {
            last_focus_display_sig = next_focus_sig;
            dock.set_focus_state(focus_state.clone());
            needs_redraw = true;
        }
        widgets.set_focus_dimming(cfg.focus.dim_secondary_widgets && focus_state.is_focusing());

        // Feed WASAPI loopback audio spectrum only while audio is actually playing (0% CPU in silence).
        let mut audio_viz_animating = false;
        if cfg.enable_audio_visualizer {
            let spectrum_active = audio_spectrum_svc.is_active() || !audio_spectrum_svc.is_silent();
            if spectrum_active {
                let bands = audio_spectrum_svc.bands();
                dock.set_audio_spectrum(&bands);
                widgets.set_audio_spectrum(&bands);
                screensaver.set_audio_spectrum(&bands);
                audio_spectrum_was_active = true;
                if !fullscreen_report.is_any_fullscreen() || screensaver.is_active() {
                    audio_viz_animating = true;
                    needs_redraw = true;
                }
            } else if audio_spectrum_was_active {
                let zero = [0.0f32; 16];
                dock.set_audio_spectrum(&zero);
                widgets.set_audio_spectrum(&zero);
                screensaver.set_audio_spectrum(&zero);
                audio_spectrum_was_active = false;
                needs_redraw = true;
            }
        } else if audio_spectrum_was_active {
            let zero = [0.0f32; 16];
            dock.set_audio_spectrum(&zero);
            widgets.set_audio_spectrum(&zero);
            screensaver.set_audio_spectrum(&zero);
            audio_spectrum_was_active = false;
            needs_redraw = true;
        }

        if pending_display_change.is_some_and(|due| now >= due) {
            pending_display_change = None;
            let next_monitors = enumerate_monitors();
            if !next_monitors.is_empty() {
                power_suspended = false;
                monitors = next_monitors;
                dock.reset_work_area_backoff();
                if cfg.taskbar.hide_native {
                    hide_native_taskbar();
                }
                if dock.sync_monitors(&cfg, &monitors).unwrap_or(false) {
                    let refreshed = enumerate_monitors();
                    if !refreshed.is_empty() {
                        monitors = refreshed;
                    }
                }
                let _ = widgets.sync_widgets(&cfg, &monitors);
                let _ = wallpaper.sync_monitors(&cfg, &monitors);
                if let Some(dup) = &mut desktop_dup {
                    dup.rebuild(now);
                }
                schedule_backdrop_refresh(&mut pending_backdrop_refreshes, now, false);
                needs_redraw = true;
            }
        }

        // Foreground window transition triggers immediate running-app & taskbar checks
        let fg_hwnd = unsafe { GetForegroundWindow().0 as isize };
        let fg_changed = fg_hwnd != last_fg_hwnd;
        if fg_changed {
            last_fg_hwnd = fg_hwnd;
        }
        if WIN_GEOMETRY_DIRTY.swap(false, Ordering::AcqRel)
            && dock.needs_desktop_window_poll(&cfg)
            && dock.refresh_desktop_window_presence(&cfg)
        {
            needs_redraw = true;
        }

        // 2-second low-overhead telemetry, audio, tray, wallpaper sync, and clock checks
        if now - last_2s >= Duration::from_secs(2) {
            last_2s = now;
            if let Some((cached_id, cached_stamp, _)) = custom_theme_cache.as_ref() {
                if custom_theme_file_stamp(cached_id) != *cached_stamp {
                    custom_theme_cache = None;
                    needs_redraw = true;
                }
            }
            let next_bat = query_system_battery_status();
            if next_bat != sys_battery {
                sys_battery = next_bat;
                needs_redraw = true;
            }
            if !tray.is_added() {
                tray.readd();
            }
            if !power_suspended && pending_display_change.is_none() {
                let live_monitors = enumerate_monitors();
                if !live_monitors.is_empty() {
                    if cfg.taskbar.hide_native {
                        enforce_native_taskbars_hidden();
                    }
                    let topology_changed = live_monitors.len() != monitors.len()
                        || live_monitors.iter().zip(monitors.iter()).any(|(a, b)| {
                            a.id != b.id
                                || a.x != b.x
                                || a.y != b.y
                                || a.width != b.width
                                || a.height != b.height
                                || a.dpi_x != b.dpi_x
                                || a.hmonitor_raw != b.hmonitor_raw
                        });
                    if topology_changed {
                        pending_display_change = Some(now + DISPLAY_CHANGE_DEBOUNCE);
                    } else {
                        monitors = live_monitors;
                        if dock.reconcile_work_areas(&cfg, &monitors) {
                            let refreshed = enumerate_monitors();
                            if !refreshed.is_empty() {
                                monitors = refreshed;
                            }
                            needs_redraw = true;
                        }
                    }
                }
            }
            let tel_rev = telemetry.revision();
            if tel_rev != last_telemetry_rev {
                last_telemetry_rev = tel_rev;
                hw = telemetry.sample();
                needs_redraw = true;
            }
            if dock.refresh_audio() {
                needs_redraw = true;
            }
            let next_alarm =
                resolve_active_alarm_badge(&mut quick_timer, now, widgets.active_timer_badge());
            if next_alarm != last_alarm_badge {
                last_alarm_badge = next_alarm.clone();
                dock.active_alarm_label = next_alarm;
                needs_redraw = true;
            }
            if !cfg.wallpaper.enabled {
                let wp_sig = native_wallpaper_signature();
                if wp_sig != last_native_wp_sig {
                    last_native_wp_sig = wp_sig;
                    schedule_backdrop_refresh(&mut pending_backdrop_refreshes, now, true);
                }
            }
            if cfg.screensaver.enabled {
                audio_playing =
                    cfg.screensaver.block_on_media_playback && is_system_audio_playing();
                match screensaver.poll_idle_trigger(
                    &cfg,
                    &monitors,
                    &media,
                    fullscreen_report.is_any_fullscreen(),
                    audio_playing,
                ) {
                    Ok(true) => {
                        needs_redraw = true;
                    }
                    Ok(false) => {}
                    Err(err) if device.is_device_lost() || is_device_lost_error(&err) => {
                        tracing::warn!(
                            "GPU device lost during screensaver idle trigger ({err:#}); scheduling recovery"
                        );
                        device.note_device_lost();
                        needs_redraw = true;
                    }
                    Err(err) => return Err(err),
                }
            } else {
                audio_playing = false;
            }
            let wp_sync = wallpaper.sync_status();
            if wp_sync != last_wp_sync_state {
                last_wp_sync_state = wp_sync.clone();
                match wp_sync {
                    ThemeSyncState::Completed {
                        theme,
                        downloaded,
                        total_in_pack,
                    } => {
                        settings.status_banner = format!(
                            "{} pack ready ({} downloaded, {} total)",
                            theme.display_name(),
                            downloaded,
                            total_in_pack
                        );
                    }
                    ThemeSyncState::OfflineFallback { theme, .. } => {
                        settings.status_banner = format!(
                            "{} offline fallback: using starter wallpaper pack",
                            theme.display_name()
                        );
                    }
                    ThemeSyncState::Idle | ThemeSyncState::Syncing(_) => {}
                }
            }
            if want_notifications {
                let notif_snap = notifications_svc.snapshot();
                if notif_snap != last_notifications_snap {
                    last_notifications_snap = notif_snap.clone();
                    dock.set_notifications_snapshot(notif_snap);
                    needs_redraw = true;
                }
            }
            if settings.is_open() {
                settings.set_diagnostics(DiagnosticsSnapshot::capture(
                    fps_tracker.fps(),
                    cfg.launcher.enabled,
                    cfg.context_menu.desktop_enabled
                        && !fullscreen_report.is_any_fullscreen()
                        && !screensaver.is_active(),
                    device_lost_recoveries,
                ));
            }
        }

        let settings_open_now = settings.is_open();
        if settings_open_now && !settings_was_open {
            settings.set_diagnostics(DiagnosticsSnapshot::capture(
                fps_tracker.fps(),
                cfg.launcher.enabled,
                cfg.context_menu.desktop_enabled
                    && !fullscreen_report.is_any_fullscreen()
                    && !screensaver.is_active(),
                device_lost_recoveries,
            ));
        }
        settings_was_open = settings_open_now;

        // Refresh running windows on foreground change or every 1.5s
        if fg_changed || now - last_windows_check >= Duration::from_millis(1500) {
            last_windows_check = now;
            if fg_changed {
                let next_fullscreen = query_fullscreen_report();
                if next_fullscreen != fullscreen_report {
                    fullscreen_report = next_fullscreen;
                    if let Some(engine) = &battery_engine {
                        engine.set_fullscreen(fullscreen_report.is_any_fullscreen());
                    }
                    needs_redraw = true;
                }
            }
            if fg_changed
                && !power_suspended
                && pending_display_change.is_none()
                && !monitors.is_empty()
                && cfg.taskbar.hide_native
            {
                enforce_native_taskbars_hidden();
            }
            if dock.refresh_running_windows() {
                if launcher.is_open() {
                    sync_launcher_open_windows(&dock, &mut launcher);
                }
                needs_redraw = true;
            }
            if dock.refresh_desktop_window_presence(&cfg) {
                needs_redraw = true;
            }
            if has_visible_dock_widget(&cfg, &monitors, DockWidgetKind::VirtualDesktops) {
                let vd_snap = query_virtual_desktops();
                if vd_snap != last_virtual_desktops {
                    last_virtual_desktops = vd_snap.clone();
                    dock.set_virtual_desktops(vd_snap);
                    needs_redraw = true;
                }
            }
        }

        // 500ms fullscreen, dock-overlap dodge, SMTC, and clock-display checks
        if now - last_fullscreen_check >= Duration::from_millis(500) {
            last_fullscreen_check = now;
            if dock.refresh_desktop_window_presence(&cfg) {
                needs_redraw = true;
            }
            let next_fullscreen = query_fullscreen_report();
            if next_fullscreen != fullscreen_report {
                fullscreen_report = next_fullscreen;
                if let Some(engine) = &battery_engine {
                    engine.set_fullscreen(fullscreen_report.is_any_fullscreen());
                }
                needs_redraw = true;
            }
            if let Some(engine) = &battery_engine {
                let rev = engine.revision();
                if rev != last_battery_rev {
                    last_battery_rev = rev;
                    battery_snap = engine.snapshot();
                    needs_redraw = true;
                }
            } else if battery_snap.engine_running {
                battery_snap = BatterySnapshot::default();
                last_battery_rev = 0;
                needs_redraw = true;
            }
            let conn_rev = connectivity_svc.revision();
            if conn_rev != last_connectivity_rev {
                last_connectivity_rev = conn_rev;
                connectivity_snap = connectivity_svc.snapshot();
                needs_redraw = true;
            }
            let conn_popup_open = dock.is_connectivity_popup_open();
            if conn_popup_open != last_connectivity_popup_open {
                last_connectivity_popup_open = conn_popup_open;
                connectivity_svc.set_fast_polling(conn_popup_open);
            }
            let clock_sig =
                current_clock_signature(cfg.dock.clock_24h, cfg.dock.clock_show_seconds);
            if clock_sig != last_clock_sig {
                last_clock_sig = clock_sig;
                needs_redraw = true;
            }
            if quick_timer.is_some() {
                let next_alarm =
                    resolve_active_alarm_badge(&mut quick_timer, now, widgets.active_timer_badge());
                if next_alarm != last_alarm_badge {
                    last_alarm_badge = next_alarm.clone();
                    dock.active_alarm_label = next_alarm;
                    needs_redraw = true;
                }
            }
            let smtc_rev = smtc_snapshot_revision();
            if smtc_rev != last_smtc_rev {
                last_smtc_rev = smtc_rev;
                media = query_smtc_snapshot(cfg.widgets.enabled || cfg.dock.enabled);
                needs_redraw = true;
            } else if media.active
                && media.is_playing
                && (cfg.dock.show_lyrics_in_dock || dock.has_active_popup())
            {
                needs_redraw = true;
            }
        }

        if !needs_redraw && dock.needs_cursor_poll(&cfg) {
            let cursor_pt = get_cursor_screen();
            if cursor_pt != last_cursor_screen || dock.has_pending_cursor_timer() {
                last_cursor_screen = cursor_pt;
                if dock.poll_cursor_state_changed(&cfg, cursor_pt, &fullscreen_report) {
                    last_fullscreen_check = now;
                    fullscreen_report = query_fullscreen_report();
                    if dock.poll_cursor_state_changed(&cfg, cursor_pt, &fullscreen_report) {
                        needs_redraw = true;
                    }
                }
            }
        } else if !needs_redraw && !dock.needs_cursor_poll(&cfg) {
            last_cursor_screen = None;
        }

        let idle_battery_policy = evaluate_battery_policy(&cfg, sys_battery);
        let pause_wallpaper_idle =
            fullscreen_report.is_any_fullscreen() || idle_battery_policy.pause_wallpaper_rotation;
        if !needs_redraw && wallpaper.tick_idle_rotation(&cfg, dt, pause_wallpaper_idle) {
            needs_redraw = true;
        }

        // Poll Shift-drag window tiling overlay only while dragging a window or overlay is open.
        let movesize_active = WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire);
        if !fullscreen_report.is_any_fullscreen()
            && !screensaver.is_active()
            && !color_picker.is_open()
        {
            if movesize_active || tiling_overlay.is_open() {
                let tev = tiling_overlay.poll_shift_drag(&cfg, &monitors);
                match tev {
                    TilingEvent::OverlayShown => {
                        tracing::debug!(
                            "Tiling overlay shown (layout={:?}, hovered={:?})",
                            tiling_overlay.active_layout(),
                            tiling_overlay.hovered_zone_id()
                        );
                    }
                    TilingEvent::Snapped { .. } => {
                        dock.refresh_desktop_window_presence(&cfg);
                    }
                    TilingEvent::None | TilingEvent::Cancelled => {}
                }
                if !matches!(tev, TilingEvent::None) || tiling_overlay.is_dirty() {
                    needs_redraw = true;
                }
            }
        } else if tiling_overlay.is_open() {
            tiling_overlay.close();
            needs_redraw = true;
        }

        if color_picker.is_open() && color_picker.sync_cursor_monitor(&monitors) {
            needs_redraw = true;
        }

        // Poll DXGI Desktop Duplication only when live refraction is enabled, on AC power, and not fullscreen.
        if let Some(dup) = &mut desktop_dup {
            let pause_live_dup = fullscreen_report.is_any_fullscreen()
                || screensaver.is_active()
                || !sys_battery.ac_online
                || sys_battery.battery_saver
                || idle_battery_policy.active;
            dup.set_paused(pause_live_dup);
            if pause_live_dup {
                if live_refraction_had_frames {
                    live_refraction_had_frames = false;
                    let _ = apply_clean_backdrops(
                        &cfg,
                        &device,
                        &monitors,
                        &wallpaper,
                        &mut dock,
                        &mut widgets,
                        &mut settings,
                        &mut onboarding,
                        &mut tiling_overlay,
                    );
                    needs_redraw = true;
                }
            } else {
                match dup.update() {
                    DuplicationStatus::Updated => {
                        let live_mbs = collect_live_duplication_backdrops(dup, &monitors);
                        if !live_mbs.is_empty() {
                            dock.apply_monitor_backdrops(&cfg, &live_mbs);
                            widgets.apply_monitor_backdrops(&live_mbs);
                            settings.apply_monitor_backdrops(&live_mbs);
                            onboarding.apply_monitor_backdrops(&live_mbs);
                            tiling_overlay.apply_monitor_backdrops(&live_mbs);
                            live_refraction_had_frames = true;
                            needs_redraw = true;
                        }
                    }
                    DuplicationStatus::Unavailable => {
                        if live_refraction_had_frames {
                            live_refraction_had_frames = false;
                            let _ = apply_clean_backdrops(
                                &cfg,
                                &device,
                                &monitors,
                                &wallpaper,
                                &mut dock,
                                &mut widgets,
                                &mut settings,
                                &mut onboarding,
                                &mut tiling_overlay,
                            );
                            needs_redraw = true;
                        }
                    }
                    DuplicationStatus::NoChange
                    | DuplicationStatus::Throttled
                    | DuplicationStatus::Paused => {}
                }
            }
        }

        if launcher.needs_redraw()
            || onboarding.is_dirty()
            || color_picker.is_dirty()
            || tiling_overlay.is_dirty()
        {
            needs_redraw = true;
        }

        let mut due_backdrop_refresh = false;
        if pending_backdrop_refreshes
            .first()
            .is_some_and(|&t| now >= t)
        {
            pending_backdrop_refreshes.retain(|&t| t > now);
            due_backdrop_refresh = true;
            needs_redraw = true;
        }

        let mut animating = false;
        if needs_redraw {
            let (target_tokens, battery_policy) = resolve_frame_theme_and_battery(
                &cfg,
                current_local_hour(),
                windows_light_theme,
                sys_battery,
                &mut custom_theme_cache,
            );
            let target_accent = resolve_accent(&cfg, &target_tokens, &wallpaper);
            animating |= theme_anim.step(&target_tokens, target_accent, dt);
            let tokens = theme_anim.tokens.clone();
            let accent = theme_anim.accent;
            let cursor_pt = get_cursor_screen();
            let any_fullscreen = fullscreen_report.is_any_fullscreen();
            let pause_wallpaper = any_fullscreen || battery_policy.pause_wallpaper_rotation;
            let mut render_err: Option<anyhow::Error> = None;

            wallpaper.set_accent(accent);
            wallpaper.set_battery_state(!sys_battery.ac_online, sys_battery.battery_saver);
            if let Some([cx, cy]) = cursor_pt {
                wallpaper.set_cursor_pos(cx, cy);
            }

            match wallpaper.update_and_render(&cfg, dt, pause_wallpaper) {
                Ok(a) => animating |= a,
                Err(err) => render_err = Some(err),
            }
            if render_err.is_none() && !device.is_device_lost() {
                if !live_refraction_had_frames && wallpaper.take_live_backdrops_updated() {
                    let mbs = wallpaper.monitor_backdrops();
                    dock.apply_monitor_backdrops(&cfg, &mbs);
                    widgets.apply_monitor_backdrops(&mbs);
                    settings.apply_monitor_backdrops(&mbs);
                    onboarding.apply_monitor_backdrops(&mbs);
                    tiling_overlay.apply_monitor_backdrops(&mbs);
                }
                if !live_refraction_had_frames
                    && wallpaper.take_backdrop_invalidated()
                    && !apply_clean_backdrops(
                        &cfg,
                        &device,
                        &monitors,
                        &wallpaper,
                        &mut dock,
                        &mut widgets,
                        &mut settings,
                        &mut onboarding,
                        &mut tiling_overlay,
                    )
                {
                    schedule_backdrop_refresh(&mut pending_backdrop_refreshes, now, false);
                }
                if !live_refraction_had_frames
                    && due_backdrop_refresh
                    && !apply_clean_backdrops(
                        &cfg,
                        &device,
                        &monitors,
                        &wallpaper,
                        &mut dock,
                        &mut widgets,
                        &mut settings,
                        &mut onboarding,
                        &mut tiling_overlay,
                    )
                {
                    let mut overlay_hwnds = Vec::new();
                    dock.collect_overlay_hwnds(&mut overlay_hwnds);
                    widgets.collect_overlay_hwnds(&mut overlay_hwnds);
                    if let Some(sh) = settings.hwnd() {
                        overlay_hwnds.push(sh);
                    }
                    if let Some(oh) = onboarding.hwnd() {
                        overlay_hwnds.push(oh);
                    }
                    if let Some(ch) = color_picker.hwnd() {
                        overlay_hwnds.push(ch);
                    }
                    if let Some(shared) = capture_shared_desktop_backdrop(&device, &overlay_hwnds, 2)
                    {
                        dock.apply_shared_backdrop(&cfg, &shared);
                        widgets.apply_shared_backdrop(&shared);
                        settings.apply_shared_backdrop(&shared);
                    } else {
                        dock.refresh_all_backdrops(&cfg);
                        widgets.refresh_all_backdrops();
                        settings.refresh_backdrop();
                    }
                }
                let conn_popup_open = dock.is_connectivity_popup_open();
                if conn_popup_open != last_connectivity_popup_open {
                    last_connectivity_popup_open = conn_popup_open;
                    connectivity_svc.set_fast_polling(conn_popup_open);
                }
                match dock.update_and_render(
                    &cfg,
                    &tokens,
                    accent,
                    &hw,
                    &media,
                    &battery_snap,
                    &connectivity_snap,
                    dt,
                    elapsed,
                    cursor_pt,
                    &fullscreen_report,
                ) {
                    Ok(a) => {
                        animating |= a;
                        let pending_dock_events = dock.take_pending_events();
                        if !pending_dock_events.is_empty() {
                            handle_dock_events(
                                &mut app_ctx!(),
                                pending_dock_events,
                                now,
                                &mut DockEventExtras {
                                    tray: &tray,
                                    theme_anim: &theme_anim,
                                    last_tray_menu_closed: &mut last_tray_menu_closed,
                                    connectivity_svc: &connectivity_svc,
                                    any_fullscreen,
                                },
                            );
                            animating = true;
                        }
                    }
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() {
                match widgets.update_and_render(
                    &cfg,
                    &tokens,
                    accent,
                    &hw,
                    &media,
                    &battery_snap,
                    dt,
                    elapsed,
                ) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() {
                match launcher.update_and_render(
                    &cfg,
                    &tokens,
                    accent,
                    &hw,
                    &media,
                    dt,
                    elapsed,
                ) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() {
                match screensaver.update_and_render(
                    &cfg,
                    &monitors,
                    accent,
                    &media,
                    dt,
                    elapsed,
                    any_fullscreen,
                    audio_playing,
                ) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() && settings.needs_render() {
                settings.set_wallpaper_state(
                    wallpaper.list_pack_wallpapers(),
                    wallpaper.current_wallpaper_path(),
                );
                match settings.render(
                    &cfg,
                    &monitors,
                    &battery_snap,
                    &tokens,
                    accent,
                    elapsed,
                    dt,
                ) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() && onboarding.needs_render() {
                match onboarding.render(&cfg, &tokens, accent, dt, elapsed) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() && tiling_overlay.needs_render() {
                match tiling_overlay.render(cfg.language, &tokens, accent, dt, elapsed) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }
            if render_err.is_none() && !device.is_device_lost() && color_picker.needs_render() {
                match color_picker.render(cfg.language, &tokens, accent, elapsed) {
                    Ok(a) => animating |= a,
                    Err(err) => render_err = Some(err),
                }
            }

            let device_lost = device.is_device_lost()
                || render_err.as_ref().is_some_and(is_device_lost_error);

            if device_lost {
                if let Some(err) = render_err.take() {
                    tracing::warn!(
                        "GPU device lost during frame render ({err:#}); recreating render device and surfaces"
                    );
                } else {
                    tracing::warn!(
                        "GPU device lost detected; recreating render device and surfaces"
                    );
                }
                let reopen_settings = settings.is_open();
                let reopen_onboarding = onboarding.is_open();
                miniglass_render::clear_d2d_resource_caches();
                match RenderDevice::new() {
                    Ok(new_device) => {
                        device_lost_recoveries = device_lost_recoveries.saturating_add(1);
                        device = new_device;
                        desktop_dup = if cfg.live_refraction_enabled {
                            Some(DesktopDuplicator::new(
                                device.clone(),
                                live_refraction_dup_config(),
                            ))
                        } else {
                            None
                        };
                        live_refraction_had_frames = false;
                        dock.replace_device(device.clone());
                        widgets.replace_device(device.clone());
                        launcher.replace_device(device.clone());
                        wallpaper.replace_device(device.clone());
                        screensaver.replace_device(device.clone());
                        settings.replace_device(device.clone());
                        onboarding.replace_device(device.clone());
                        color_picker.replace_device(device.clone());
                        tiling_overlay.replace_device(device.clone());
                        monitors = enumerate_monitors();
                        if dock.sync_monitors(&cfg, &monitors).unwrap_or(false) {
                            monitors = enumerate_monitors();
                        }
                        if let Err(err) = widgets.sync_widgets(&cfg, &monitors) {
                            tracing::warn!(
                                "widgets.sync_widgets failed after GPU device recovery: {err:#}"
                            );
                        }
                        if let Err(err) = wallpaper.sync_monitors(&cfg, &monitors) {
                            tracing::warn!(
                                "wallpaper.sync_monitors failed after GPU device recovery: {err:#}"
                            );
                        }
                        if reopen_settings {
                            if let Err(err) = settings.open(&monitors) {
                                tracing::warn!(
                                    "settings.open failed after GPU device recovery: {err:#}"
                                );
                            }
                        }
                        if reopen_onboarding {
                            if let Err(err) = onboarding.open(&monitors) {
                                tracing::warn!(
                                    "onboarding.open failed after GPU device recovery: {err:#}"
                                );
                            }
                        }
                        if cfg.taskbar.hide_native {
                            enforce_native_taskbars_hidden();
                        }
                        if !apply_clean_backdrops(
                            &cfg,
                            &device,
                            &monitors,
                            &wallpaper,
                            &mut dock,
                            &mut widgets,
                            &mut settings,
                            &mut onboarding,
                            &mut tiling_overlay,
                        ) {
                            schedule_backdrop_refresh(&mut pending_backdrop_refreshes, now, false);
                        }
                        needs_redraw = true;
                        animating = false;
                    }
                    Err(err) => {
                        tracing::error!(
                            "Failed to recreate GPU RenderDevice after device loss: {err:#}; will retry"
                        );
                        std::thread::sleep(Duration::from_millis(250));
                        needs_redraw = true;
                        animating = false;
                    }
                }
            } else if let Some(err) = render_err {
                return Err(err);
            } else {
                device.commit_frame();
                fps_tracker.record_frame(now);
                needs_redraw = animating || launcher.needs_redraw();
            }
        }

        // Keep the WM_ENDSESSION config snapshot fresh without blocking idle frames.
        if needs_redraw || animating {
            if let Ok(mut guard) = shutdown_cfg.lock() {
                if *guard != cfg {
                    *guard = cfg.clone();
                }
            }
        }

        // Pace active animations to VSync with DwmFlush; sleep event-driven when idle (~0% CPU)
        if animating || launcher.needs_redraw() || audio_viz_animating {
            if animating {
                if unsafe { DwmFlush().is_err() } {
                    std::thread::sleep(Duration::from_millis(8));
                }
            } else {
                let mut msg = MSG::default();
                let has_msg = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE).as_bool() };
                if !has_msg && unsafe { DwmFlush().is_err() } {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        } else {
            let mut wait_ms = if color_picker.is_open() {
                16
            } else if tiling_overlay.is_open() {
                if WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) {
                    16
                } else {
                    tiling_overlay
                        .flash_remaining()
                        .map(|d| d.as_millis().clamp(1, 500) as u32)
                        .unwrap_or(16)
                }
            } else if dock.needs_cursor_poll(&cfg)
                || (cfg.tiling.enabled
                    && cfg.tiling.hold_shift_to_tile
                    && !fullscreen_report.is_any_fullscreen()
                    && !screensaver.is_active()
                    && WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire))
            {
                60
            } else {
                500
            };
            if let Some(dup) = &desktop_dup {
                if let Some(next_poll) = dup.next_poll_in() {
                    let dup_ms = next_poll
                        .as_millis()
                        .clamp(16, u128::from(wait_ms)) as u32;
                    wait_ms = wait_ms.min(dup_ms);
                }
            }
            if let Some(&next_t) = pending_backdrop_refreshes.first() {
                let rem = next_t
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, u128::from(wait_ms)) as u32;
                wait_ms = wait_ms.min(rem);
            }
            if let Some(due) = pending_display_change {
                let rem = due
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, u128::from(wait_ms)) as u32;
                wait_ms = wait_ms.min(rem);
            }
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, wait_ms, QS_ALLINPUT);
            }
        }
    }

    // Guaranteed clean restoration on exit: disable input hooks immediately, tear down DirectComposition
    // and WorkerW surfaces, flush DWM, restore the native Windows taskbar right away, then stop services.
    sync_tiling_hotkeys(host_hwnd, false, &mut tiling_hotkeys_registered);
    drop(win_event_hook);
    drop(hotkey_guard);
    desktop_hook.set_enabled(false);
    drop(tiling_overlay);
    drop(color_picker);
    drop(onboarding);
    drop(settings);
    drop(screensaver);
    drop(launcher);
    drop(widgets);
    drop(dock);
    drop(wallpaper);
    drop(desktop_dup);
    device.commit_frame();
    unsafe {
        let _ = DwmFlush();
    }
    remove_all_reserved_appbars();
    restore_native_taskbar();
    let _ = cfg.save(&cfg_path);
    drop(desktop_hook);
    drop(tray);
    drop(audio_spectrum_svc);
    drop(notifications_svc);
    drop(connectivity_svc);
    if let Some(mut engine) = battery_engine.take() {
        engine.stop();
    }
    drop(device);
    unsafe {
        if !host_hwnd.0.is_null() {
            let _ = RemoveClipboardFormatListener(host_hwnd);
            let _ = DeregisterShellHookWindow(host_hwnd);
            let _ = SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, 0);
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(host_hwnd);
        }
    }
    drop(host_state_box);
    miniglass_render::clear_d2d_resource_caches();
    miniglass_core::clear_audio_endpoint_cache();
    Ok(())
}

fn is_device_lost_error(err: &anyhow::Error) -> bool {
    for cause in err.chain() {
        if let Some(win_err) = cause.downcast_ref::<windows::core::Error>() {
            if is_device_lost_hresult(win_err.code().0) {
                return true;
            }
        }
    }
    let msg = format!("{err:#}").to_ascii_uppercase();
    msg.contains("0X887A0005")
        || msg.contains("0X887A0006")
        || msg.contains("0X887A0007")
        || msg.contains("0X8899000C")
        || msg.contains("DXGI_ERROR_DEVICE_REMOVED")
        || msg.contains("DXGI_ERROR_DEVICE_HUNG")
        || msg.contains("DXGI_ERROR_DEVICE_RESET")
        || msg.contains("D2DERR_RECREATE_TARGET")
}

fn get_cursor_screen() -> Option<[i32; 2]> {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() {
            return Some([pt.x, pt.y]);
        }
    }
    None
}

fn current_clock_signature(_use_24h: bool, show_seconds: bool) -> (u16, u16, u16, u16) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let sec = if show_seconds { st.wSecond } else { 0 };
    (st.wDay, st.wHour, st.wMinute, sec)
}
fn has_visible_dock_widget(
    cfg: &MiniGlassConfig,
    monitors: &[MonitorInfo],
    kind: DockWidgetKind,
) -> bool {
    if !cfg.dock.enabled {
        return false;
    }
    if monitors.is_empty() {
        return cfg
            .dock
            .default_monitor
            .effective_widgets(&cfg.dock.custom_buttons)
            .iter()
            .any(|w| w.visible && w.kind == kind);
    }
    monitors.iter().any(|m| {
        let mcfg = cfg.dock.config_for_monitor(&m.id);
        mcfg.enabled
            && mcfg
                .effective_widgets(&cfg.dock.custom_buttons)
                .iter()
                .any(|w| w.visible && w.kind == kind)
    })
}

fn focus_display_signature(state: &FocusModeState) -> (miniglass_core::FocusPhase, bool, u64) {
    let rem_secs = state.remaining().as_secs() + u64::from(state.remaining().subsec_nanos() > 0);
    (state.phase(), state.is_paused(), rem_secs)
}

fn live_refraction_dup_config() -> DuplicationConfig {
    DuplicationConfig {
        min_interval_ms: 33,
        idle_after_ms: 1500,
        idle_poll_interval_ms: 250,
        blur_passes: 2,
    }
}

fn collect_live_duplication_backdrops(
    dup: &DesktopDuplicator,
    monitors: &[MonitorInfo],
) -> Vec<(MonitorInfo, SharedBackdrop)> {
    monitors
        .iter()
        .filter_map(|m| {
            dup.backdrop_for_rect(m.x, m.y, m.width, m.height)
                .map(|bd| (m.clone(), bd))
        })
        .collect()
}

struct FpsTracker {
    last_frame_at: Option<Instant>,
    smoothed_fps: f32,
}

impl FpsTracker {
    fn new() -> Self {
        Self {
            last_frame_at: None,
            smoothed_fps: 0.0,
        }
    }

    fn record_frame(&mut self, now: Instant) {
        if let Some(prev) = self.last_frame_at {
            let dt = now.saturating_duration_since(prev).as_secs_f32();
            // Ignore long idle gaps so recent FPS reflects active rendering cadence.
            if (0.001..=0.25).contains(&dt) {
                let inst_fps = (1.0 / dt).clamp(1.0, 240.0);
                if self.smoothed_fps <= 0.1 {
                    self.smoothed_fps = inst_fps;
                } else {
                    self.smoothed_fps = self.smoothed_fps * 0.85 + inst_fps * 0.15;
                }
            }
        }
        self.last_frame_at = Some(now);
    }

    fn fps(&self) -> f32 {
        self.smoothed_fps
    }
}

fn terminate_process_by_pid(pid: u32, expected_name: &str) -> bool {
    if pid <= 4 || pid == std::process::id() {
        return false;
    }
    let expected = expected_name.trim();
    if expected.is_empty() || is_protected_system_process(expected, pid) {
        return false;
    }
    unsafe {
        let Ok(handle) = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            false,
            pid,
        ) else {
            return false;
        };
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        if QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_err()
        {
            let _ = CloseHandle(handle);
            return false;
        }
        let full_path = String::from_utf16_lossy(&buf[..size as usize]);
        let actual_name = Path::new(&full_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if !actual_name.eq_ignore_ascii_case(expected)
            || is_protected_system_process(actual_name, pid)
        {
            let _ = CloseHandle(handle);
            return false;
        }
        let ok = TerminateProcess(handle, 1).is_ok();
        let _ = CloseHandle(handle);
        ok
    }
}

fn next_unique_todo_id(todos: &[TodoItem]) -> String {
    let mut n = todos.len() + 1;
    loop {
        let cand = format!("t-{n}");
        if !todos.iter().any(|t| t.id == cand) {
            return cand;
        }
        n += 1;
    }
}

fn format_quick_timer_clock(total_secs: u64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

struct QuickTimer {
    label: String,
    ends_at: Instant,
    finished_at: Option<Instant>,
}

impl QuickTimer {
    fn new(secs: u64, label: String, now: Instant) -> Self {
        Self {
            label,
            ends_at: now + Duration::from_secs(secs.max(1)),
            finished_at: None,
        }
    }

    fn badge(&self, now: Instant) -> Option<String> {
        if now < self.ends_at {
            let rem = self.ends_at.saturating_duration_since(now);
            let secs = rem.as_secs() + u64::from(rem.subsec_nanos() > 0);
            Some(format_quick_timer_clock(secs))
        } else if let Some(done_at) = self.finished_at {
            if now.saturating_duration_since(done_at) < Duration::from_secs(5) {
                if self.label.is_empty() || self.label == "Timer" {
                    Some("00:00".to_string())
                } else {
                    Some(self.label.clone())
                }
            } else {
                None
            }
        } else {
            Some("00:00".to_string())
        }
    }
}

fn resolve_active_alarm_badge(
    quick_timer: &mut Option<QuickTimer>,
    now: Instant,
    widget_badge: Option<String>,
) -> Option<String> {
    if let Some(qt) = quick_timer.as_mut() {
        if now >= qt.ends_at && qt.finished_at.is_none() {
            qt.finished_at = Some(now);
            tracing::info!("Quick timer '{}' finished", qt.label);
        }
        if let Some(badge) = qt.badge(now) {
            return Some(badge);
        }
        *quick_timer = None;
    }
    widget_badge
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_device_lost_error_detects_win32_hresults_and_wrapped_chains() {
        let removed: anyhow::Error =
            windows::core::Error::from(windows::core::HRESULT(0x887A_0005u32 as i32)).into();
        let wrapped = removed.context("present failed");
        assert!(is_device_lost_error(&wrapped));

        let recreate: anyhow::Error =
            windows::core::Error::from(windows::core::HRESULT(0x8899_000Cu32 as i32)).into();
        assert!(is_device_lost_error(&recreate));

        let unrelated: anyhow::Error =
            windows::core::Error::from(windows::core::HRESULT(0x8000_4005u32 as i32)).into();
        assert!(!is_device_lost_error(&unrelated));
    }

    #[test]
    fn fps_tracker_smooths_active_frames_and_ignores_idle_gaps() {
        let mut tracker = FpsTracker::new();
        let t0 = Instant::now();
        tracker.record_frame(t0);
        assert_eq!(tracker.fps(), 0.0);

        for i in 1..=10 {
            tracker.record_frame(t0 + Duration::from_millis(i * 16));
        }
        assert!(tracker.fps() > 55.0 && tracker.fps() < 66.0);

        // A long 5-second idle gap must not drag the measured active FPS down.
        let before_idle = tracker.fps();
        tracker.record_frame(t0 + Duration::from_secs(6));
        assert_eq!(tracker.fps(), before_idle);
    }

    #[test]
    fn focus_display_signature_tracks_phase_pause_and_rounded_seconds() {
        let mut state = FocusModeState::default();
        let idle = focus_display_signature(&state);
        assert_eq!(idle, (miniglass_core::FocusPhase::Idle, false, 0));

        state.start_work();
        let started = focus_display_signature(&state);
        assert_eq!(started, (miniglass_core::FocusPhase::Work, false, 25 * 60));

        state.tick(Duration::from_millis(250));
        assert_eq!(focus_display_signature(&state).2, 25 * 60);
        state.tick(Duration::from_millis(800));
        assert_eq!(focus_display_signature(&state).2, 25 * 60 - 1);
    }

    #[test]
    fn quick_timer_formats_and_expires_to_widget_fallback() {
        let t0 = Instant::now();
        let mut qt = Some(QuickTimer::new(90, "Tea".into(), t0));
        assert_eq!(
            resolve_active_alarm_badge(&mut qt, t0, None),
            Some("01:30".into())
        );
        assert_eq!(
            resolve_active_alarm_badge(&mut qt, t0 + Duration::from_secs(90), None),
            Some("Tea".into())
        );
        assert_eq!(
            resolve_active_alarm_badge(
                &mut qt,
                t0 + Duration::from_secs(96),
                Some("04:00".into())
            ),
            Some("04:00".into())
        );
        assert!(qt.is_none());
        assert_eq!(format_quick_timer_clock(3661), "01:01:01");
    }

    #[test]
    fn next_unique_todo_id_skips_existing_ids() {
        let items = vec![
            TodoItem {
                id: "t-1".into(),
                text: "One".into(),
                done: false,
                deadline: None,
            },
            TodoItem {
                id: "t-3".into(),
                text: "Three".into(),
                done: false,
                deadline: None,
            },
        ];
        assert_eq!(next_unique_todo_id(&items), "t-4");
    }
}
