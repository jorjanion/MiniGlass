#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings_ui;
mod tray;

use anyhow::Result;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::StationsAndDesktops::{
    GetUserObjectInformationW, UOI_NAME,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetCursorPos, MessageBoxW,
    MsgWaitForMultipleObjects, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, TranslateMessage, MB_ICONERROR, MB_OK, MSG, PM_REMOVE, QS_ALLINPUT,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WNDCLASSEXW,
};

use miniglass_core::{
    enable_per_monitor_dpi_v2, enforce_native_taskbars_hidden, ensure_taskbar_recovered_on_startup,
    enumerate_monitors, hide_native_taskbar, is_fullscreen_or_busy, query_smtc_snapshot,
    restore_native_taskbar, AccentMode, MiniGlassConfig, Rgba, TelemetryCollector, ThemeId,
    ThemeTokens,
};
use miniglass_dock::{DockController, DockEvent};
use miniglass_launcher::win_hook::WinHotkeyGuard;
use miniglass_launcher::{LauncherAction, LauncherController};
use miniglass_render::RenderDevice;
use miniglass_screensaver::ScreensaverController;
use miniglass_updater::{apply_update_if_safe, check_latest_release, download_and_verify, UpdateOutcome};
use miniglass_wallpaper::WallpaperController;
use miniglass_widgets::WidgetsController;

use crate::settings_ui::{SettingsEvent, SettingsWindow};
use crate::tray::{TrayCommand, TrayIcon, WM_OPEN_SETTINGS, WM_TRAY_CALLBACK};

enum BgUpdateMsg {
    Checked(String),
    Downloaded { version: String, pkg: std::path::PathBuf },
    Error(String),
}

fn current_desktop_name() -> String {
    unsafe {
        if let Ok(hdesk) = windows::Win32::System::StationsAndDesktops::GetThreadDesktop(GetCurrentThreadId()) {
            let mut buf = [0u16; 128];
            let mut needed = 0u32;
            if GetUserObjectInformationW(
                windows::Win32::Foundation::HANDLE(hdesk.0),
                UOI_NAME,
                Some(buf.as_mut_ptr() as *mut _),
                (buf.len() * 2) as u32,
                Some(&mut needed),
            )
            .is_ok()
            {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let raw = String::from_utf16_lossy(&buf[..end]);
                let clean: String = raw
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                if !clean.is_empty() {
                    return clean;
                }
            }
        }
    }
    "Default".to_string()
}

fn show_fatal_error(msg: &str) {
    let text: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("MiniGlass Startup Error"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn main() {
    if let Err(err) = run_app() {
        restore_native_taskbar();
        let msg = format!("MiniGlass failed to start:\n\n{err:#}");
        tracing::error!("{msg}");
        show_fatal_error(&msg);
        std::process::exit(1);
    }
}

fn run_app() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--restore-taskbar") {
        restore_native_taskbar();
        return Ok(());
    }
    if args.iter().any(|a| a == "--disable-autostart") {
        let exe = std::env::current_exe()?;
        miniglass_core::autostart::set_autostart(false, &exe.to_string_lossy())?;
        return Ok(());
    }
    if args.iter().any(|a| a == "--enable-autostart") {
        let exe = std::env::current_exe()?;
        miniglass_core::autostart::set_autostart(true, &exe.to_string_lossy())?;
        return Ok(());
    }
    if args.iter().any(|a| a == "--version") {
        println!("MiniGlass {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    enable_per_monitor_dpi_v2();

    // Guarantee native taskbar restoration on any panic
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_native_taskbar();
        prev_hook(info);
    }));

    // Desktop-scoped single-instance check; if already running on this desktop, open Settings
    let mutex_name = format!("Local\\MiniGlassSingleInstanceMutex_{}", current_desktop_name());
    let mutex_w: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
    let _instance_mutex = unsafe {
        let m = CreateMutexW(None, true, PCWSTR(mutex_w.as_ptr()))?;
        if windows::Win32::Foundation::GetLastError()
            == windows::Win32::Foundation::ERROR_ALREADY_EXISTS
        {
            if let Ok(existing) = FindWindowW(w!("MiniGlassHostWindow"), None) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(existing, WM_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
                }
            }
            return Ok(());
        }
        m
    };

    let log_dir = MiniGlassConfig::config_dir();
    let _ = std::fs::create_dir_all(&log_dir);
    if let Ok(log_file) = std::fs::File::create(log_dir.join("miniglass.log")) {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("info")
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(log_file))
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt().with_env_filter("info").try_init();
    }

    let cfg_path = MiniGlassConfig::default_config_path();
    let mut cfg = MiniGlassConfig::load_or_default(&cfg_path);
    ensure_taskbar_recovered_on_startup(cfg.taskbar.hide_native);
    if cfg.taskbar.hide_native {
        hide_native_taskbar();
    }

    let host_hwnd = create_hidden_host_window()?;
    let mut tray = TrayIcon::new(host_hwnd);
    let wm_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

    let device = RenderDevice::new()?;
    let mut monitors = enumerate_monitors();

    let mut telemetry = TelemetryCollector::new(cfg.enable_nvidia_nvml);
    let mut hw = telemetry.sample();
    let mut media = query_smtc_snapshot(true);

    let mut dock = DockController::new(device.clone());
    dock.sync_monitors(&cfg, &monitors)?;
    dock.refresh_running_windows();

    let mut launcher = LauncherController::new(device.clone());
    let (win_tx, win_rx) = mpsc::channel::<()>();
    let hotkey_guard = WinHotkeyGuard::install(cfg.launcher.hotkey_mode, win_tx)?;
    hotkey_guard.set_enabled(cfg.launcher.enabled, cfg.launcher.hotkey_mode);

    let mut widgets = WidgetsController::new(device.clone());
    widgets.sync_widgets(&cfg, &monitors)?;

    let mut wallpaper = WallpaperController::new(device.clone());
    wallpaper.sync_monitors(&cfg, &monitors)?;

    let mut screensaver = ScreensaverController::new(device.clone());
    let mut settings = SettingsWindow::new(device.clone());
    tracing::info!(
        "MiniGlass started: desktop={}, monitors={}, hide_native={}, fullscreen_at_boot={}",
        current_desktop_name(),
        monitors.len(),
        cfg.taskbar.hide_native,
        is_fullscreen_or_busy().is_fullscreen()
    );

    if args.iter().any(|a| a == "--settings") {
        let _ = settings.open(&monitors);
    }
    if args.iter().any(|a| a == "--screensaver") {
        let _ = screensaver.trigger_preview(&cfg, &monitors);
    }

    let (upd_tx, upd_rx) = mpsc::channel::<BgUpdateMsg>();
    let mut pending_update: Option<(String, std::path::PathBuf)> = None;
    let mut next_update_check = Instant::now() + Duration::from_secs(15);

    let start_time = Instant::now();
    let mut last_frame = Instant::now();
    let mut last_1hz = Instant::now();
    let mut last_fullscreen_check = Instant::now();
    let mut fullscreen_active = is_fullscreen_or_busy().is_fullscreen();
    let mut needs_redraw = true;
    let mut running = true;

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

                if msg.hwnd == host_hwnd && wm_taskbar_created != 0 && msg.message == wm_taskbar_created {
                    tray.readd();
                } else if msg.hwnd == host_hwnd && msg.message == WM_OPEN_SETTINGS {
                    let _ = settings.open(&monitors);
                    needs_redraw = true;
                } else if msg.hwnd == host_hwnd && msg.message == WM_TRAY_CALLBACK {
                    let event = (msg.lParam.0 & 0xFFFF) as u32;
                    if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                        if let Some(cmd) = tray.show_context_menu(cfg.taskbar.hide_native, cfg.widgets.edit_mode) {
                            match cmd {
                                TrayCommand::OpenLauncher => {
                                    let _ = launcher.toggle(&cfg, None);
                                    needs_redraw = true;
                                }
                                TrayCommand::OpenSettings => {
                                    let _ = settings.open(&monitors);
                                    needs_redraw = true;
                                }
                                TrayCommand::ToggleWidgetEdit => {
                                    cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                                    let _ = cfg.save(&cfg_path);
                                    needs_redraw = true;
                                }
                                TrayCommand::NextWallpaper => {
                                    wallpaper.next_wallpaper();
                                    needs_redraw = true;
                                }
                                TrayCommand::PreviewScreensaver => {
                                    let _ = screensaver.trigger_preview(&cfg, &monitors);
                                    needs_redraw = true;
                                }
                                TrayCommand::RestoreTaskbar => {
                                    cfg.taskbar.hide_native = !cfg.taskbar.hide_native;
                                    if cfg.taskbar.hide_native {
                                        hide_native_taskbar();
                                    } else {
                                        restore_native_taskbar();
                                    }
                                    let _ = cfg.save(&cfg_path);
                                    needs_redraw = true;
                                }
                                TrayCommand::RestoreAllDefaults => {
                                    cfg.restore_windows_defaults();
                                    restore_native_taskbar();
                                    hotkey_guard.set_enabled(false, cfg.launcher.hotkey_mode);
                                    let _ = dock.sync_monitors(&cfg, &monitors);
                                    let _ = widgets.sync_widgets(&cfg, &monitors);
                                    let _ = wallpaper.sync_monitors(&cfg, &monitors);
                                    let _ = cfg.save(&cfg_path);
                                    needs_redraw = true;
                                }
                                TrayCommand::CheckUpdates => {
                                    spawn_update_check(cfg.updater.github_repo.clone(), upd_tx.clone());
                                }
                                TrayCommand::Exit => {
                                    running = false;
                                }
                            }
                        }
                    }
                } else if matches!(msg.message, WM_DISPLAYCHANGE | WM_DPICHANGED) {
                    monitors = enumerate_monitors();
                    let _ = dock.sync_monitors(&cfg, &monitors);
                    let _ = widgets.sync_widgets(&cfg, &monitors);
                    let _ = wallpaper.sync_monitors(&cfg, &monitors);
                    needs_redraw = true;
                } else if screensaver.owns_hwnd(hwnd_raw) {
                    if msg.message == WM_CLOSE {
                        screensaver.wake_up();
                        needs_redraw = true;
                        continue;
                    }
                    screensaver.handle_input(msg.message, lx, ly);
                    needs_redraw = true;
                } else if settings.owns_hwnd(hwnd_raw)
                    && msg.message == WM_CLOSE
                {
                    settings.close();
                    needs_redraw = true;
                    continue;
                } else if settings.owns_hwnd(hwnd_raw)
                    && matches!(
                        msg.message,
                        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_CAPTURECHANGED
                    )
                {
                    match settings.handle_mouse(msg.message, lx, ly, &mut cfg, &monitors) {
                        SettingsEvent::ConfigChanged => {
                            apply_config_changes(
                                &cfg,
                                &cfg_path,
                                &monitors,
                                &hotkey_guard,
                                &mut dock,
                                &mut widgets,
                                &mut wallpaper,
                            );
                        }
                        SettingsEvent::RestoreTaskbarNow => {
                            cfg.taskbar.hide_native = false;
                            restore_native_taskbar();
                            let _ = cfg.save(&cfg_path);
                        }
                        SettingsEvent::RestoreAllDefaults => {
                            cfg.restore_windows_defaults();
                            restore_native_taskbar();
                            hotkey_guard.set_enabled(false, cfg.launcher.hotkey_mode);
                            let _ = dock.sync_monitors(&cfg, &monitors);
                            let _ = widgets.sync_widgets(&cfg, &monitors);
                            let _ = wallpaper.sync_monitors(&cfg, &monitors);
                            let _ = cfg.save(&cfg_path);
                        }
                        SettingsEvent::CheckUpdatesNow => {
                            settings.status_banner = "Checking GitHub Releases…".into();
                            spawn_update_check(cfg.updater.github_repo.clone(), upd_tx.clone());
                        }
                        SettingsEvent::PreviewScreensaver => {
                            settings.close();
                            let _ = screensaver.trigger_preview(&cfg, &monitors);
                        }
                        SettingsEvent::NextWallpaper => {
                            wallpaper.next_wallpaper();
                        }
                        SettingsEvent::QuitApp => {
                            running = false;
                        }
                        SettingsEvent::None => {}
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
                            handle_launcher_action(
                                act,
                                &mut cfg,
                                &cfg_path,
                                &monitors,
                                &mut settings,
                                &mut widgets,
                                &mut wallpaper,
                                &mut screensaver,
                            );
                            needs_redraw = true;
                        }
                        WM_MOUSEMOVE => {
                            let _ = launcher.handle_mouse(msg.message, lx, ly, &cfg);
                            needs_redraw = true;
                        }
                        WM_LBUTTONUP => {
                            let act = launcher.handle_mouse(msg.message, lx, ly, &cfg);
                            handle_launcher_action(
                                act,
                                &mut cfg,
                                &cfg_path,
                                &monitors,
                                &mut settings,
                                &mut widgets,
                                &mut wallpaper,
                                &mut screensaver,
                            );
                            needs_redraw = true;
                        }
                        _ => {}
                    }
                } else if widgets.owns_hwnd(hwnd_raw) && msg.message == WM_CLOSE {
                    continue;
                } else if widgets.owns_hwnd(hwnd_raw)
                    && matches!(
                        msg.message,
                        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_CAPTURECHANGED
                    )
                {
                    widgets.handle_mouse(hwnd_raw, msg.message, lx, ly, &mut cfg, &monitors);
                    if widgets.config_dirty {
                        widgets.config_dirty = false;
                        let _ = cfg.save(&cfg_path);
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
                    && matches!(msg.message, WM_LBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL)
                {
                    let events = dock.handle_mouse_input(hwnd_raw, msg.message, lx, ly, wheel);
                    for ev in events {
                        match ev {
                            DockEvent::OpenLauncher(mon_id) => {
                                let _ = launcher.toggle(&cfg, Some(&mon_id));
                            }
                            DockEvent::OpenSettings => {
                                let _ = settings.open(&monitors);
                            }
                            _ => {}
                        }
                    }
                    needs_redraw = true;
                }

                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }

        if !running {
            break;
        }

        // Check Win-key solo trigger
        while win_rx.try_recv().is_ok() {
            if screensaver.is_active() {
                screensaver.wake_up();
            } else {
                let _ = launcher.toggle(&cfg, None);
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
                }
                BgUpdateMsg::Error(e) => settings.status_banner = format!("Update check: {e}"),
            }
            needs_redraw = true;
        }

        // Periodic update check + deferred fullscreen retry
        if cfg.updater.enabled && Instant::now() >= next_update_check {
            next_update_check = Instant::now()
                + Duration::from_secs((cfg.updater.check_interval_minutes.max(15) * 60) as u64);
            spawn_update_check(cfg.updater.github_repo.clone(), upd_tx.clone());
        }
        if let Some((ver, pkg)) = &pending_update {
            if cfg.updater.auto_install_silent {
                if let Ok(UpdateOutcome::InstallingAndRestarting(_)) =
                    apply_update_if_safe(pkg, ver, cfg.updater.defer_in_fullscreen)
                {
                    break;
                }
            }
        }

        // 1 Hz low-overhead telemetry, SMTC, taskbar enforcement, and running window list refresh
        if now - last_1hz >= Duration::from_secs(1) {
            last_1hz = now;
            if cfg.taskbar.hide_native {
                enforce_native_taskbars_hidden();
            }
            hw = telemetry.sample();
            media = query_smtc_snapshot(cfg.widgets.enabled);
            dock.refresh_running_windows();
            dock.active_alarm_label = widgets.active_timer_badge();
            needs_redraw = true;
        }

        if needs_redraw || now - last_fullscreen_check >= Duration::from_millis(200) {
            last_fullscreen_check = now;
            let next_fullscreen = is_fullscreen_or_busy().is_fullscreen();
            if next_fullscreen != fullscreen_active {
                fullscreen_active = next_fullscreen;
                needs_redraw = true;
            }
        }

        if !needs_redraw && dock.needs_cursor_poll(&cfg) {
            let cursor_pt = get_cursor_screen();
            if dock.poll_cursor_state_changed(&cfg, cursor_pt, fullscreen_active) {
                last_fullscreen_check = now;
                fullscreen_active = is_fullscreen_or_busy().is_fullscreen();
                if dock.poll_cursor_state_changed(&cfg, cursor_pt, fullscreen_active) {
                    needs_redraw = true;
                }
            }
        }

        let mut animating = false;
        if needs_redraw {
            let tokens = ThemeTokens::from_preset(cfg.theme);
            let accent = resolve_accent(&cfg, &tokens, &wallpaper);
            let cursor_pt = get_cursor_screen();
            animating |= wallpaper.update_and_render(&cfg, dt, fullscreen_active)?;
            animating |= dock.update_and_render(
                &cfg,
                &tokens,
                accent,
                &hw,
                &media,
                dt,
                elapsed,
                cursor_pt,
                fullscreen_active,
            )?;
            animating |= widgets.update_and_render(
                &cfg,
                &tokens,
                accent,
                &hw,
                &media,
                dt,
                elapsed,
            )?;
            animating |= launcher.update_and_render(
                &cfg,
                &tokens,
                accent,
                &hw,
                &media,
                dt,
                elapsed,
            )?;
            animating |= screensaver.update_and_render(
                &cfg,
                &monitors,
                accent,
                &media,
                dt,
                elapsed,
                fullscreen_active,
            )?;
            if settings.is_open() {
                settings.render(&cfg, &monitors, &tokens, accent, elapsed)?;
            }
            needs_redraw = animating;
        }

        // Event-driven wait: ~0% CPU when idle, immediate wakeup on input or next frame
        let wait_ms = if animating {
            1
        } else if dock.needs_cursor_poll(&cfg) {
            33
        } else {
            250
        };
        unsafe {
            let _ = MsgWaitForMultipleObjects(None, false, wait_ms, QS_ALLINPUT);
        }
    }

    // Guaranteed clean restoration on exit
    drop(hotkey_guard);
    drop(dock);
    restore_native_taskbar();
    let _ = cfg.save(&cfg_path);
    Ok(())
}

fn resolve_accent(
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    wallpaper: &WallpaperController,
) -> [f32; 4] {
    match cfg.accent_mode {
        AccentMode::AdaptiveWallpaper => {
            if cfg.wallpaper.enabled {
                wallpaper.current_palette.accent.to_array()
            } else {
                tokens.default_accent
            }
        }
        AccentMode::Manual => Rgba::from_hex(&cfg.manual_accent_hex)
            .map(|c| c.to_array())
            .unwrap_or(tokens.default_accent),
    }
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

fn apply_config_changes(
    cfg: &MiniGlassConfig,
    cfg_path: &std::path::Path,
    monitors: &[miniglass_core::MonitorInfo],
    hotkey_guard: &WinHotkeyGuard,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
) {
    if cfg.taskbar.hide_native {
        hide_native_taskbar();
    } else {
        restore_native_taskbar();
    }
    hotkey_guard.set_enabled(cfg.launcher.enabled, cfg.launcher.hotkey_mode);
    let _ = dock.sync_monitors(cfg, monitors);
    let _ = widgets.sync_widgets(cfg, monitors);
    let _ = wallpaper.sync_monitors(cfg, monitors);
    let _ = cfg.save(cfg_path);
}

#[allow(clippy::too_many_arguments)]
fn handle_launcher_action(
    act: LauncherAction,
    cfg: &mut MiniGlassConfig,
    cfg_path: &std::path::Path,
    monitors: &[miniglass_core::MonitorInfo],
    settings: &mut SettingsWindow,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    screensaver: &mut ScreensaverController,
) {
    match act {
        LauncherAction::OpenSettings => {
            let _ = settings.open(monitors);
        }
        LauncherAction::LaunchWidget(_) => {
            cfg.widgets.enabled = true;
            let _ = widgets.sync_widgets(cfg, monitors);
            let _ = cfg.save(cfg_path);
        }
        LauncherAction::SystemCommand(cmd) => match cmd.as_str() {
            "restore_taskbar" => {
                cfg.taskbar.hide_native = false;
                restore_native_taskbar();
                let _ = cfg.save(cfg_path);
            }
            "edit_widgets" => {
                cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                let _ = cfg.save(cfg_path);
            }
            "next_wallpaper" => wallpaper.next_wallpaper(),
            "screensaver" => {
                let _ = screensaver.trigger_preview(cfg, monitors);
            }
            "theme_liquid" => {
                cfg.theme = ThemeId::LiquidGlass;
                let _ = cfg.save(cfg_path);
            }
            "theme_matte" => {
                cfg.theme = ThemeId::FrostedMatte;
                let _ = cfg.save(cfg_path);
            }
            "theme_oled" => {
                cfg.theme = ThemeId::OledPure;
                let _ = cfg.save(cfg_path);
            }
            "theme_light" => {
                cfg.theme = ThemeId::CrystalLight;
                let _ = cfg.save(cfg_path);
            }
            "lock" => {
                let _ = std::process::Command::new("rundll32.exe")
                    .args(["user32.dll,LockWorkStation"])
                    .spawn();
            }
            "sleep" => {
                let _ = std::process::Command::new("rundll32.exe")
                    .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                    .spawn();
            }
            "restart" => {
                let _ = std::process::Command::new("shutdown.exe")
                    .args(["/r", "/t", "0"])
                    .spawn();
            }
            "shutdown" => {
                let _ = std::process::Command::new("shutdown.exe")
                    .args(["/s", "/t", "0"])
                    .spawn();
            }
            _ => {}
        },
        LauncherAction::None => {}
    }
}

fn spawn_update_check(repo: String, tx: mpsc::Sender<BgUpdateMsg>) {
    std::thread::spawn(move || {
        match check_latest_release(&repo, env!("CARGO_PKG_VERSION")) {
            Ok(None) => {
                let _ = tx.send(BgUpdateMsg::Checked(format!(
                    "Up to date (v{})",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            Ok(Some(info)) => match download_and_verify(&info) {
                Ok(pkg) => {
                    let _ = tx.send(BgUpdateMsg::Downloaded {
                        version: info.version,
                        pkg,
                    });
                }
                Err(e) => {
                    let _ = tx.send(BgUpdateMsg::Error(e.to_string()));
                }
            },
            Err(e) => {
                let _ = tx.send(BgUpdateMsg::Error(e.to_string()));
            }
        }
    });
}

fn create_hidden_host_window() -> Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let cls = w!("MiniGlassHostWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            Default::default(),
            cls,
            w!("MiniGlassHost"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )?;
        Ok(hwnd)
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
