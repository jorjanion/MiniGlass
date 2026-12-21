#![cfg_attr(not(test), windows_subsystem = "windows")]

mod color_picker;
mod desktop_menu;
mod onboarding;
mod settings_ui;
mod tiling_overlay;
mod tray;

use anyhow::Result;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::StationsAndDesktops::{
    GetUserObjectInformationW, UOI_NAME,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT, MOD_WIN, VK_DOWN,
    VK_LEFT, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DispatchMessageW, FindWindowW,
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, MessageBoxW, MsgWaitForMultipleObjects,
    PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterShellHookWindow,
    RegisterWindowMessageW, SetWindowLongPtrW, SystemParametersInfoW, TranslateMessage,
    CREATESTRUCTW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GWLP_USERDATA,
    MB_ICONERROR, MB_OK, MSG, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT,
    SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPI_SETWORKAREA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_ENDSESSION, WM_HOTKEY,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCREATE, WM_NULL, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_THEMECHANGED, WM_TIMER, WNDCLASSEXW,
};

use miniglass_battery::{build_hardware_diagnostics_report, BatteryEngine};
use miniglass_core::config::TodoItem;
use miniglass_core::{
    enable_per_monitor_dpi_v2, enforce_native_taskbars_hidden, ensure_taskbar_recovered_on_startup,
    enumerate_monitors, evaluate_battery_policy, execute_power_action, hide_native_taskbar,
    is_system_audio_playing, open_windows_bluetooth_settings, open_windows_network_settings,
    open_windows_power_settings, query_fullscreen_report, query_smtc_snapshot,
    query_system_battery_status, query_virtual_desktops, query_windows_apps_use_light_theme,
    remove_all_reserved_appbars, resolve_effective_theme_with_battery, resolve_theme_tokens,
    restore_native_taskbar, set_default_audio_output_device, smtc_snapshot_revision, AccentMode,
    AudioSpectrumService, BatteryAutomationEffect, BatterySnapshot, ConnectivityService,
    DiagnosticsSnapshot, DockWidgetKind, FocusModeState, FullscreenReport, MiniGlassConfig,
    MonitorInfo, NotificationService, NotificationsSnapshot, PowerAction, Rgba,
    SystemBatteryStatus, TelemetryCollector, ThemeId, ThemeScheduleMode, ThemeTokens,
    VirtualDesktopSnapshot, WidgetInstanceConfig, WidgetKind,
};
use miniglass_dock::{DockController, DockEvent, FocusAction, NotificationAction};
use miniglass_launcher::quick_actions::is_protected_system_process;
use miniglass_launcher::win_hook::WinHotkeyGuard;
use miniglass_launcher::{
    LauncherAction, LauncherController, LauncherQuickCommand, OpenWindowEntry,
};
use miniglass_render::{
    capture_shared_desktop_backdrop, is_device_lost_hresult, load_native_wallpaper_backdrops,
    DesktopDuplicator, DuplicationConfig, DuplicationStatus, GlassMenuTheme, RenderDevice,
    SharedBackdrop,
};
use miniglass_screensaver::ScreensaverController;
use miniglass_updater::{
    apply_update_if_safe, check_latest_release, download_and_verify, UpdateOutcome,
};
use miniglass_wallpaper::{ThemeSyncState, WallpaperController};
use miniglass_widgets::{
    centered_widget_origin_dip, next_unique_widget_id, WidgetEvent, WidgetsController,
};

use crate::color_picker::{ColorPickerEvent, ColorPickerOverlay, RgbColor};
use crate::desktop_menu::{
    show_context_menu_for_trigger, ContextMenuTrigger, DesktopContextHookGuard, DesktopMenuOutcome,
};
use crate::onboarding::{OnboardingEvent, OnboardingWindow};
use crate::settings_ui::{SettingsEvent, SettingsTab, SettingsWindow};
use crate::tiling_overlay::{TilingDirection, TilingEvent, TilingOverlay};
use crate::tray::{TrayCommand, TrayIcon, WM_OPEN_SETTINGS, WM_TRAY_CALLBACK};

enum BgUpdateMsg {
    Checked(String),
    Downloaded { version: String, pkg: PathBuf },
    Error(String),
}

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const HSHELL_FLASH: usize = 0x8006;
const HOTKEY_TILE_LEFT: i32 = 9101;
const HOTKEY_TILE_RIGHT: i32 = 9102;
const HOTKEY_TILE_UP: i32 = 9103;
const HOTKEY_TILE_DOWN: i32 = 9104;

const PBT_APMSUSPEND: usize = 0x0004;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const DISPLAY_CHANGE_DEBOUNCE: Duration = Duration::from_millis(600);

#[derive(Debug, Clone, Copy)]
enum HostEvent {
    TrayClick(u32),
    OpenSettings,
    DisplayChanged,
    WorkAreaChanged,
    WallpaperChanged,
    TaskbarCreated,
    ClipboardUpdated,
    WindowFlashing(isize),
    ThemeSettingChanged,
    PowerStatusChanged,
    PowerSuspend,
    TilingArrow(TilingDirection),
}

struct HostState {
    tx: mpsc::Sender<HostEvent>,
    wm_taskbar_created: u32,
    wm_shell_hook: u32,
    cfg_path: PathBuf,
    shutdown_cfg: Arc<Mutex<MiniGlassConfig>>,
}

static WIN_GEOMETRY_DIRTY: AtomicBool = AtomicBool::new(false);
static WINDOW_MOVESIZE_ACTIVE: AtomicBool = AtomicBool::new(false);
static WIN_EVENT_WAKE_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_SYSTEM_MOVESIZESTART {
        WINDOW_MOVESIZE_ACTIVE.store(true, Ordering::Release);
        let hwnd_raw = WIN_EVENT_WAKE_HWND.load(Ordering::Acquire);
        if hwnd_raw != 0 {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut std::ffi::c_void),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
        }
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        let hwnd_raw = WIN_EVENT_WAKE_HWND.load(Ordering::Acquire);
        if hwnd_raw != 0 {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut std::ffi::c_void),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
        }
        return;
    }
    if event == EVENT_OBJECT_LOCATIONCHANGE && (id_object != OBJID_WINDOW.0 || id_child != 0) {
        return;
    }
    WIN_GEOMETRY_DIRTY.store(true, Ordering::Release);
}

struct WinEventHookGuard {
    system_hook: HWINEVENTHOOK,
    location_hook: HWINEVENTHOOK,
}

impl WinEventHookGuard {
    fn install() -> Self {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let system_hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        let location_hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        Self {
            system_hook,
            location_hook,
        }
    }

    fn set_wake_hwnd(&self, hwnd_raw: isize) {
        WIN_EVENT_WAKE_HWND.store(hwnd_raw, Ordering::Release);
    }
}

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        WIN_EVENT_WAKE_HWND.store(0, Ordering::Release);
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        unsafe {
            if !self.system_hook.0.is_null() {
                let _ = UnhookWinEvent(self.system_hook);
            }
            if !self.location_hook.0.is_null() {
                let _ = UnhookWinEvent(self.location_hook);
            }
        }
    }
}

struct InstanceMutexGuard(HANDLE);

impl Drop for InstanceMutexGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn current_desktop_name() -> String {
    unsafe {
        if let Ok(hdesk) =
            windows::Win32::System::StationsAndDesktops::GetThreadDesktop(GetCurrentThreadId())
        {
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

    // Desktop-scoped single-instance check; if already running on this desktop, open Settings
    let mutex_name = format!("Local\\MiniGlassSingleInstanceMutex_{}", current_desktop_name());
    let mutex_w: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
    let _instance_mutex = unsafe {
        let m = CreateMutexW(None, true, PCWSTR(mutex_w.as_ptr()))?;
        let guard = InstanceMutexGuard(m);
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
        *acquired_mutex = true;
        guard
    };

    // Guarantee crash logging and native taskbar restoration on any panic
    // (installed only after acquiring the single-instance mutex).
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let crash_path = MiniGlassConfig::config_dir().join("miniglass-crash.log");
        write_panic_crash_log(&crash_path, info);
        remove_all_reserved_appbars();
        restore_native_taskbar();
        prev_hook(info);
    }));

    let log_dir = MiniGlassConfig::config_dir();
    let _ = std::fs::create_dir_all(&log_dir);
    rotate_log_file(&log_dir);
    if let Some(log_writer) = SizeCappedLogWriter::new(log_dir.clone(), MAX_LOG_BYTES) {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("info")
            .with_ansi(false)
            .with_writer(log_writer)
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
                        handle_settings_event(
                            ev,
                            now,
                            &device,
                            &mut cfg,
                            &cfg_path,
                            &mut monitors,
                            &mut last_hide_native,
                            &mut last_backdrop_cfg_key,
                            &mut pending_backdrop_refreshes,
                            &mut custom_theme_cache,
                            &hotkey_guard,
                            &desktop_hook,
                            &mut dock,
                            &mut launcher,
                            &mut widgets,
                            &mut wallpaper,
                            &mut screensaver,
                            &mut settings,
                            &mut onboarding,
                            &mut tiling_overlay,
                            &mut battery_engine,
                            &mut battery_snap,
                            &mut last_battery_rev,
                            fullscreen_report.is_any_fullscreen(),
                            &upd_tx,
                            host_hwnd_raw,
                            &update_check_in_progress,
                            &mut running,
                        );
                    }
                    if settings_redraw {
                        needs_redraw = true;
                    }
                } else if settings.owns_hwnd(hwnd_raw) && msg.message == WM_KEYDOWN {
                    let _ = TranslateMessage(&msg);
                    let ev = settings.handle_key(msg.wParam.0 as u16, &mut cfg);
                    handle_settings_event(
                        ev,
                        now,
                        &device,
                        &mut cfg,
                        &cfg_path,
                        &mut monitors,
                        &mut last_hide_native,
                        &mut last_backdrop_cfg_key,
                        &mut pending_backdrop_refreshes,
                        &mut custom_theme_cache,
                        &hotkey_guard,
                        &desktop_hook,
                        &mut dock,
                        &mut launcher,
                        &mut widgets,
                        &mut wallpaper,
                        &mut screensaver,
                        &mut settings,
                        &mut onboarding,
                        &mut tiling_overlay,
                        &mut battery_engine,
                        &mut battery_snap,
                        &mut last_battery_rev,
                        fullscreen_report.is_any_fullscreen(),
                        &upd_tx,
                        host_hwnd_raw,
                        &update_check_in_progress,
                        &mut running,
                    );
                    needs_redraw = true;
                    let _ = DispatchMessageW(&msg);
                    continue;
                } else if settings.owns_hwnd(hwnd_raw) && msg.message == WM_CHAR {
                    if let Some(ch) = char::from_u32(msg.wParam.0 as u32) {
                        let ev = settings.handle_char(ch, &mut cfg);
                        handle_settings_event(
                            ev,
                            now,
                            &device,
                            &mut cfg,
                            &cfg_path,
                            &mut monitors,
                            &mut last_hide_native,
                            &mut last_backdrop_cfg_key,
                            &mut pending_backdrop_refreshes,
                            &mut custom_theme_cache,
                            &hotkey_guard,
                            &desktop_hook,
                            &mut dock,
                            &mut launcher,
                            &mut widgets,
                            &mut wallpaper,
                            &mut screensaver,
                            &mut settings,
                            &mut onboarding,
                            &mut tiling_overlay,
                            &mut battery_engine,
                            &mut battery_snap,
                            &mut last_battery_rev,
                            fullscreen_report.is_any_fullscreen(),
                            &upd_tx,
                            host_hwnd_raw,
                            &update_check_in_progress,
                            &mut running,
                        );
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
                                now,
                                &device,
                                &mut cfg,
                                &cfg_path,
                                &mut monitors,
                                &mut last_hide_native,
                                &mut last_backdrop_cfg_key,
                                &mut pending_backdrop_refreshes,
                                &mut custom_theme_cache,
                                &mut settings,
                                &mut dock,
                                &mut widgets,
                                &mut wallpaper,
                                &mut screensaver,
                                &mut onboarding,
                                &mut tiling_overlay,
                            );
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
                            handle_launcher_action(
                                act,
                                now,
                                &device,
                                &mut cfg,
                                &cfg_path,
                                &mut monitors,
                                &mut last_hide_native,
                                &mut last_backdrop_cfg_key,
                                &mut pending_backdrop_refreshes,
                                &mut custom_theme_cache,
                                &mut settings,
                                &mut dock,
                                &mut widgets,
                                &mut wallpaper,
                                &mut screensaver,
                                &mut onboarding,
                                &mut tiling_overlay,
                            );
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
                        handle_widget_events(
                            widget_events,
                            &mut cfg,
                            &cfg_path,
                            &monitors,
                            &mut settings,
                            &mut dock,
                            &mut widgets,
                            battery_engine.as_ref(),
                        );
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
                            pending,
                            now,
                            &device,
                            &tray,
                            &theme_anim,
                            &mut cfg,
                            &cfg_path,
                            &mut monitors,
                            &mut last_hide_native,
                            &mut last_backdrop_cfg_key,
                            &mut pending_backdrop_refreshes,
                            &mut last_tray_menu_closed,
                            &mut custom_theme_cache,
                            &hotkey_guard,
                            &desktop_hook,
                            &mut dock,
                            &mut launcher,
                            &mut widgets,
                            &mut wallpaper,
                            &mut screensaver,
                            &mut settings,
                            &mut onboarding,
                            &mut tiling_overlay,
                            &mut battery_engine,
                            &mut battery_snap,
                            &mut last_battery_rev,
                            &connectivity_svc,
                            fullscreen_report.is_any_fullscreen(),
                            &upd_tx,
                            host_hwnd_raw,
                            &update_check_in_progress,
                            &mut running,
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
                        events,
                        now,
                        &device,
                        &tray,
                        &theme_anim,
                        &mut cfg,
                        &cfg_path,
                        &mut monitors,
                        &mut last_hide_native,
                        &mut last_backdrop_cfg_key,
                        &mut pending_backdrop_refreshes,
                        &mut last_tray_menu_closed,
                        &mut custom_theme_cache,
                        &hotkey_guard,
                        &desktop_hook,
                        &mut dock,
                        &mut launcher,
                        &mut widgets,
                        &mut wallpaper,
                        &mut screensaver,
                        &mut settings,
                        &mut onboarding,
                        &mut tiling_overlay,
                        &mut battery_engine,
                        &mut battery_snap,
                        &mut last_battery_rev,
                        &connectivity_svc,
                        fullscreen_report.is_any_fullscreen(),
                        &upd_tx,
                        host_hwnd_raw,
                        &update_check_in_progress,
                        &mut running,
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
                            cfg.language,
                        ) {
                            apply_tray_command(
                                cmd,
                                now,
                                &device,
                                &mut cfg,
                                &cfg_path,
                                &mut monitors,
                                &mut last_hide_native,
                                &mut last_backdrop_cfg_key,
                                &mut pending_backdrop_refreshes,
                                &mut custom_theme_cache,
                                &hotkey_guard,
                                &desktop_hook,
                                &mut dock,
                                &mut launcher,
                                &mut widgets,
                                &mut wallpaper,
                                &mut screensaver,
                                &mut settings,
                                &mut onboarding,
                                &mut tiling_overlay,
                                &mut battery_engine,
                                &mut battery_snap,
                                &mut last_battery_rev,
                                &upd_tx,
                                host_hwnd_raw,
                                &update_check_in_progress,
                                &mut running,
                            );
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
                }
                DesktopMenuOutcome::PrevWallpaper => {
                    wallpaper.prev_wallpaper();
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
            if cursor_pt != last_cursor_screen {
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
                                pending_dock_events,
                                now,
                                &device,
                                &tray,
                                &theme_anim,
                                &mut cfg,
                                &cfg_path,
                                &mut monitors,
                                &mut last_hide_native,
                                &mut last_backdrop_cfg_key,
                                &mut pending_backdrop_refreshes,
                                &mut last_tray_menu_closed,
                                &mut custom_theme_cache,
                                &hotkey_guard,
                                &desktop_hook,
                                &mut dock,
                                &mut launcher,
                                &mut widgets,
                                &mut wallpaper,
                                &mut screensaver,
                                &mut settings,
                                &mut onboarding,
                                &mut tiling_overlay,
                                &mut battery_engine,
                                &mut battery_snap,
                                &mut last_battery_rev,
                                &connectivity_svc,
                                any_fullscreen,
                                &upd_tx,
                                host_hwnd_raw,
                                &update_check_in_progress,
                                &mut running,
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

    // Guaranteed clean restoration on exit: drop hooks and UI controllers before destroying host_hwnd
    // and clearing Direct2D resource caches.
    sync_tiling_hotkeys(host_hwnd, false, &mut tiling_hotkeys_registered);
    drop(win_event_hook);
    drop(desktop_hook);
    drop(hotkey_guard);
    drop(tray);
    drop(tiling_overlay);
    drop(color_picker);
    drop(onboarding);
    drop(settings);
    drop(screensaver);
    drop(launcher);
    drop(widgets);
    drop(wallpaper);
    drop(dock);
    drop(desktop_dup);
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
    remove_all_reserved_appbars();
    restore_native_taskbar();
    let _ = cfg.save(&cfg_path);
    miniglass_render::clear_d2d_resource_caches();
    miniglass_core::clear_audio_endpoint_cache();
    Ok(())
}

type BackdropCfgKey = (
    bool,
    ThemeId,
    miniglass_core::config::WallpaperPackMode,
    String,
);

type CustomThemeCache = Option<(String, Option<(u64, u128)>, ThemeTokens)>;

fn custom_theme_file_stamp(custom_id: &str) -> Option<(u64, u128)> {
    let dir = miniglass_core::user_themes_dir();
    let slug: String = custom_id
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !slug.is_empty() {
        let direct = dir.join(format!("{slug}.json"));
        if let Some(stamp) = file_stamp(&direct) {
            return Some(stamp);
        }
    }
    file_stamp(&dir)
}

#[allow(clippy::too_many_arguments)]
fn refresh_backdrops_if_changed(
    now: Instant,
    cfg: &MiniGlassConfig,
    device: &RenderDevice,
    monitors: &[MonitorInfo],
    wallpaper: &WallpaperController,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
) {
    let next_backdrop_cfg_key = (
        cfg.wallpaper.enabled,
        cfg.theme,
        cfg.wallpaper.pack_mode,
        cfg.wallpaper.folder_path.clone(),
    );
    if next_backdrop_cfg_key != *last_backdrop_cfg_key {
        *last_backdrop_cfg_key = next_backdrop_cfg_key;
        if !apply_clean_backdrops(
            cfg,
            device,
            monitors,
            wallpaper,
            dock,
            widgets,
            settings,
            onboarding,
            tiling_overlay,
        ) && !cfg.wallpaper.enabled
        {
            schedule_backdrop_refresh(pending_backdrop_refreshes, now, false);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn restore_all_defaults(
    now: Instant,
    device: &RenderDevice,
    cfg: &mut MiniGlassConfig,
    cfg_path: &Path,
    monitors: &mut Vec<MonitorInfo>,
    last_hide_native: &mut bool,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
    custom_theme_cache: &mut CustomThemeCache,
    hotkey_guard: &WinHotkeyGuard,
    desktop_hook: &DesktopContextHookGuard,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
    battery_engine: &mut Option<BatteryEngine>,
    battery_snap: &mut BatterySnapshot,
    last_battery_rev: &mut u64,
) {
    *custom_theme_cache = None;
    cfg.restore_windows_defaults();
    *last_hide_native = false;
    *last_backdrop_cfg_key = (
        cfg.wallpaper.enabled,
        cfg.theme,
        cfg.wallpaper.pack_mode,
        cfg.wallpaper.folder_path.clone(),
    );
    restore_native_taskbar();
    hotkey_guard.set_enabled(false, cfg.launcher.hotkey_mode);
    desktop_hook.set_enabled(false);
    sync_battery_engine(battery_engine, cfg, false);
    *battery_snap = BatterySnapshot::default();
    *last_battery_rev = 0;
    if dock.sync_monitors(cfg, monitors).unwrap_or(false) {
        *monitors = enumerate_monitors();
    }
    let _ = widgets.sync_widgets(cfg, monitors);
    let _ = wallpaper.sync_monitors(cfg, monitors);
    let _ = cfg.save(cfg_path);
    if !apply_clean_backdrops(
        cfg,
        device,
        monitors,
        wallpaper,
        dock,
        widgets,
        settings,
        onboarding,
        tiling_overlay,
    ) && !cfg.wallpaper.enabled
    {
        schedule_backdrop_refresh(pending_backdrop_refreshes, now, false);
    }
}

fn sync_launcher_open_windows(dock: &DockController, launcher: &mut LauncherController) {
    let entries: Vec<OpenWindowEntry> = dock
        .running_windows_snapshot()
        .iter()
        .map(|w| OpenWindowEntry {
            hwnd_raw: w.hwnd_raw,
            title: w.title.clone(),
            exe_path: w.exe_path.clone(),
        })
        .collect();
    launcher.set_open_windows(entries);
}

fn current_local_hour() -> u8 {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (st.wHour % 24) as u8
}

fn apply_battery_blur_policy(tokens: &mut ThemeTokens, reduce_blur: bool) {
    if reduce_blur {
        tokens.blur_radius = (tokens.blur_radius * 0.45).clamp(0.0, 8.0);
    }
}

fn resolve_target_tokens_with_loader<F>(
    cfg: &MiniGlassConfig,
    local_hour: u8,
    windows_light_theme: Option<bool>,
    sys_battery: SystemBatteryStatus,
    load_custom: F,
) -> (ThemeTokens, BatteryAutomationEffect)
where
    F: FnOnce(&MiniGlassConfig) -> ThemeTokens,
{
    let battery_policy = evaluate_battery_policy(cfg, sys_battery);
    let effective_theme =
        resolve_effective_theme_with_battery(cfg, local_hour, windows_light_theme, sys_battery);
    let mut target_tokens = if let Some(override_theme) = battery_policy.override_theme {
        ThemeTokens::from_preset(override_theme)
    } else if cfg.automation.theme_schedule_mode == ThemeScheduleMode::Manual
        && cfg.active_custom_theme.is_some()
    {
        load_custom(cfg)
    } else {
        ThemeTokens::from_preset(effective_theme)
    };
    apply_battery_blur_policy(&mut target_tokens, battery_policy.reduce_blur);
    (target_tokens, battery_policy)
}

fn resolve_frame_theme_and_battery(
    cfg: &MiniGlassConfig,
    local_hour: u8,
    windows_light_theme: Option<bool>,
    sys_battery: SystemBatteryStatus,
    custom_theme_cache: &mut CustomThemeCache,
) -> (ThemeTokens, BatteryAutomationEffect) {
    resolve_target_tokens_with_loader(cfg, local_hour, windows_light_theme, sys_battery, |c| {
        if let Some(ref custom_id) = c.active_custom_theme {
            if let Some((cached_id, _, cached_tokens)) = custom_theme_cache.as_ref() {
                if cached_id == custom_id {
                    return cached_tokens.clone();
                }
            }
            let stamp = custom_theme_file_stamp(custom_id);
            let loaded = resolve_theme_tokens(c);
            *custom_theme_cache = Some((custom_id.clone(), stamp, loaded.clone()));
            return loaded;
        }
        *custom_theme_cache = None;
        ThemeTokens::from_preset(c.theme)
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_settings_event(
    ev: SettingsEvent,
    now: Instant,
    device: &RenderDevice,
    cfg: &mut MiniGlassConfig,
    cfg_path: &Path,
    monitors: &mut Vec<MonitorInfo>,
    last_hide_native: &mut bool,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
    custom_theme_cache: &mut CustomThemeCache,
    hotkey_guard: &WinHotkeyGuard,
    desktop_hook: &DesktopContextHookGuard,
    dock: &mut DockController,
    launcher: &mut LauncherController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    screensaver: &mut ScreensaverController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
    battery_engine: &mut Option<BatteryEngine>,
    battery_snap: &mut BatterySnapshot,
    last_battery_rev: &mut u64,
    any_fullscreen: bool,
    upd_tx: &mpsc::Sender<BgUpdateMsg>,
    wake_hwnd_raw: isize,
    update_check_in_progress: &Arc<AtomicBool>,
    running: &mut bool,
) {
    match ev {
        SettingsEvent::ConfigChanged => {
            *custom_theme_cache = None;
            apply_config_changes(
                cfg,
                cfg_path,
                monitors,
                last_hide_native,
                hotkey_guard,
                desktop_hook,
                dock,
                widgets,
                wallpaper,
                battery_engine,
                any_fullscreen,
            );
            if !cfg.battery.enabled {
                *battery_snap = BatterySnapshot::default();
                *last_battery_rev = 0;
            }
            refresh_backdrops_if_changed(
                now,
                cfg,
                device,
                monitors,
                wallpaper,
                dock,
                widgets,
                settings,
                onboarding,
                tiling_overlay,
                last_backdrop_cfg_key,
                pending_backdrop_refreshes,
            );
        }
        SettingsEvent::RestoreTaskbarNow => {
            cfg.taskbar.hide_native = false;
            *last_hide_native = false;
            restore_native_taskbar();
            let _ = cfg.save(cfg_path);
        }
        SettingsEvent::RestoreAllDefaults => {
            restore_all_defaults(
                now,
                device,
                cfg,
                cfg_path,
                monitors,
                last_hide_native,
                last_backdrop_cfg_key,
                pending_backdrop_refreshes,
                custom_theme_cache,
                hotkey_guard,
                desktop_hook,
                dock,
                widgets,
                wallpaper,
                settings,
                onboarding,
                tiling_overlay,
                battery_engine,
                battery_snap,
                last_battery_rev,
            );
        }
        SettingsEvent::CheckUpdatesNow => {
            settings.status_banner = "Checking GitHub Releases...".into();
            spawn_update_check(
                cfg.updater.github_repo.clone(),
                upd_tx.clone(),
                wake_hwnd_raw,
                update_check_in_progress.clone(),
            );
        }
        SettingsEvent::PreviewScreensaver => {
            let _ = screensaver.trigger_preview(cfg, monitors);
        }
        SettingsEvent::PrevWallpaper => {
            wallpaper.prev_wallpaper();
        }
        SettingsEvent::NextWallpaper => {
            wallpaper.next_wallpaper();
        }
        SettingsEvent::SelectWallpaper(idx) => {
            let _ = wallpaper.select_wallpaper(idx);
        }
        SettingsEvent::SyncOnlineWallpaperPack => {
            let pack_theme = match cfg.wallpaper.pack_mode {
                miniglass_core::config::WallpaperPackMode::ThemePack(id) => id,
                _ => cfg.theme,
            };
            wallpaper.sync_theme_pack(pack_theme);
            settings.status_banner = format!(
                "Syncing {} online wallpaper pack...",
                pack_theme.display_name()
            );
        }
        SettingsEvent::RefreshBattery => {
            if let Some(engine) = battery_engine {
                engine.trigger_refresh();
                settings.status_banner = "Scanning wireless peripherals...".into();
            } else {
                settings.status_banner = "Enable Peripheral Batteries engine first".into();
            }
        }
        SettingsEvent::ExportBatteryDiagnostics => {
            let report = build_hardware_diagnostics_report(&battery_snap.devices);
            let diag_path = MiniGlassConfig::config_dir().join("battery_diagnostics.md");
            match std::fs::write(&diag_path, report) {
                Ok(()) => {
                    settings.status_banner = format!("Saved {}", diag_path.display());
                }
                Err(err) => {
                    settings.status_banner = format!("Diagnostics export failed: {err}");
                }
            }
        }
        SettingsEvent::OpenLaunchpadEdit => {
            settings.close();
            sync_launcher_open_windows(dock, launcher);
            let _ = launcher.open_in_edit_mode(cfg, None);
        }
        SettingsEvent::QuitApp => {
            *running = false;
        }
        SettingsEvent::None => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_dock_events(
    events: Vec<DockEvent>,
    now: Instant,
    device: &std::sync::Arc<RenderDevice>,
    tray: &TrayIcon,
    theme_anim: &ThemeAnimator,
    cfg: &mut MiniGlassConfig,
    cfg_path: &Path,
    monitors: &mut Vec<MonitorInfo>,
    last_hide_native: &mut bool,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
    last_tray_menu_closed: &mut Instant,
    custom_theme_cache: &mut CustomThemeCache,
    hotkey_guard: &WinHotkeyGuard,
    desktop_hook: &DesktopContextHookGuard,
    dock: &mut DockController,
    launcher: &mut LauncherController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    screensaver: &mut ScreensaverController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
    battery_engine: &mut Option<BatteryEngine>,
    battery_snap: &mut BatterySnapshot,
    last_battery_rev: &mut u64,
    connectivity_svc: &ConnectivityService,
    any_fullscreen: bool,
    upd_tx: &mpsc::Sender<BgUpdateMsg>,
    wake_hwnd_raw: isize,
    update_check_in_progress: &Arc<AtomicBool>,
    running: &mut bool,
) {
    for ev in events {
        if miniglass_dock::apply_dock_event(cfg, &ev) {
            if dock.sync_monitors(cfg, monitors).unwrap_or(false) {
                *monitors = enumerate_monitors();
            }
            let _ = cfg.save(cfg_path);
        }
        match ev {
            DockEvent::OpenLauncher(mon_id) => {
                dock.close_all_popups();
                sync_launcher_open_windows(dock, launcher);
                let _ = launcher.toggle(cfg, Some(&mon_id));
            }
            DockEvent::OpenSettings => {
                dock.close_all_popups();
                let _ = settings.toggle(monitors);
            }
            DockEvent::EditPinnedApp { id, index } => {
                settings.focus_dock_pinned_app(index);
                settings.status_banner =
                    format!("Reorder or manage pinned app #{} ({id})", index + 1);
                let _ = settings.open_tab(SettingsTab::Dock, monitors);
            }
            DockEvent::ConfigureDockWidget {
                monitor_id,
                widget_id,
                kind,
            } => {
                if kind == DockWidgetKind::Battery {
                    let _ = settings.open_tab(SettingsTab::Battery, monitors);
                } else {
                    settings.select_monitor_by_id(&monitor_id, monitors);
                    settings.focus_dock_widget(&widget_id);
                    settings.status_banner = format!(
                        "Configuring {} on {}",
                        kind.display_name(),
                        monitor_id
                    );
                    let _ = settings.open_tab(SettingsTab::Dock, monitors);
                }
            }
            DockEvent::AddCustomDockButton { monitor_id } => {
                settings.select_monitor_by_id(&monitor_id, monitors);
                settings.status_banner = format!(
                    "Click '+ Add Custom Shortcut' to add a button for {monitor_id}"
                );
                let _ = settings.open_tab(SettingsTab::Dock, monitors);
            }
            DockEvent::CloseAppWindow { .. } => {
                dock.refresh_running_windows();
                if launcher.is_open() {
                    sync_launcher_open_windows(dock, launcher);
                }
                dock.refresh_desktop_window_presence(cfg);
            }
            DockEvent::OpenContextMenu
                if last_tray_menu_closed.elapsed() >= Duration::from_millis(180) =>
            {
                let menu_theme = GlassMenuTheme {
                    tokens: theme_anim.tokens.clone(),
                    accent: theme_anim.accent,
                    opacity: cfg.glass.effective_popups(),
                };
                if let Some(cmd) = tray.show_context_menu(
                    device,
                    &menu_theme,
                    cfg.taskbar.hide_native,
                    cfg.widgets.edit_mode,
                    cfg.language,
                ) {
                    apply_tray_command(
                        cmd,
                        now,
                        device,
                        cfg,
                        cfg_path,
                        monitors,
                        last_hide_native,
                        last_backdrop_cfg_key,
                        pending_backdrop_refreshes,
                        custom_theme_cache,
                        hotkey_guard,
                        desktop_hook,
                        dock,
                        launcher,
                        widgets,
                        wallpaper,
                        screensaver,
                        settings,
                        onboarding,
                        tiling_overlay,
                        battery_engine,
                        battery_snap,
                        last_battery_rev,
                        upd_tx,
                        wake_hwnd_raw,
                        update_check_in_progress,
                        running,
                    );
                    if !cfg.battery.enabled && battery_snap.engine_running {
                        *battery_snap = BatterySnapshot::default();
                        *last_battery_rev = 0;
                    }
                }
                *last_tray_menu_closed = Instant::now();
            }
            DockEvent::OpenContextMenu
            | DockEvent::NextMedia
            | DockEvent::PrevMedia
            | DockEvent::PlayPauseMedia
            | DockEvent::VolumeChanged(_)
            | DockEvent::ReorderPinnedApp { .. }
            | DockEvent::MovePinnedAppLeft { .. }
            | DockEvent::MovePinnedAppRight { .. }
            | DockEvent::PinRunningApp { .. }
            | DockEvent::UnpinApp { .. }
            | DockEvent::MoveDockWidgetLeft { .. }
            | DockEvent::MoveDockWidgetRight { .. }
            | DockEvent::SetDockWidgetZone { .. }
            | DockEvent::HideDockWidget { .. }
            | DockEvent::AddDockWidget { .. }
            | DockEvent::UpdateDockAlarms { .. }
            | DockEvent::ToggleClockSeconds
            | DockEvent::UpdateWorldClocks { .. }
            | DockEvent::ToggleDesktopWidgetsEdit => {}
            DockEvent::RefreshBattery => {
                if let Some(engine) = battery_engine {
                    engine.trigger_refresh();
                }
            }
            DockEvent::OpenBatterySettings => {
                dock.close_all_popups();
                let _ = settings.open_tab(SettingsTab::Battery, monitors);
            }
            DockEvent::MoveBatteryDevice { .. }
            | DockEvent::ToggleBatteryDeviceMute { .. }
            | DockEvent::ToggleBatteryDeviceHidden { .. }
            | DockEvent::UnhideAllBatteryDevices => {
                sync_battery_engine(battery_engine, cfg, any_fullscreen);
            }
            DockEvent::RefreshConnectivity => {
                connectivity_svc.trigger_refresh();
            }
            DockEvent::ScanWifi => {
                connectivity_svc.scan_wifi();
            }
            DockEvent::ToggleWifi(enabled) => {
                connectivity_svc.set_wifi_enabled(enabled);
            }
            DockEvent::ConnectWifi { ssid, profile_name } => {
                connectivity_svc.connect_wifi(ssid, profile_name);
            }
            DockEvent::DisconnectWifi => {
                connectivity_svc.disconnect_wifi();
            }
            DockEvent::ToggleBluetooth(enabled) => {
                connectivity_svc.set_bluetooth_enabled(enabled);
            }
            DockEvent::OpenWindowsNetworkSettings => {
                dock.close_all_popups();
                open_windows_network_settings();
            }
            DockEvent::OpenWindowsBluetoothSettings => {
                dock.close_all_popups();
                open_windows_bluetooth_settings();
            }
            DockEvent::OpenWindowsPowerSettings => {
                dock.close_all_popups();
                open_windows_power_settings();
            }
            DockEvent::PowerAction(action) => {
                dock.close_all_popups();
                execute_power_action(action);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_tray_command(
    cmd: TrayCommand,
    now: Instant,
    device: &RenderDevice,
    cfg: &mut MiniGlassConfig,
    cfg_path: &Path,
    monitors: &mut Vec<MonitorInfo>,
    last_hide_native: &mut bool,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
    custom_theme_cache: &mut CustomThemeCache,
    hotkey_guard: &WinHotkeyGuard,
    desktop_hook: &DesktopContextHookGuard,
    dock: &mut DockController,
    launcher: &mut LauncherController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    screensaver: &mut ScreensaverController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
    battery_engine: &mut Option<BatteryEngine>,
    battery_snap: &mut BatterySnapshot,
    last_battery_rev: &mut u64,
    upd_tx: &mpsc::Sender<BgUpdateMsg>,
    wake_hwnd_raw: isize,
    update_check_in_progress: &Arc<AtomicBool>,
    running: &mut bool,
) {
    match cmd {
        TrayCommand::OpenLauncher => {
            sync_launcher_open_windows(dock, launcher);
            let _ = launcher.toggle(cfg, None);
        }
        TrayCommand::OpenSettings => {
            let _ = settings.open(monitors);
        }
        TrayCommand::ToggleWidgetEdit => {
            cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
            let _ = dock.sync_monitors(cfg, monitors);
            let _ = cfg.save(cfg_path);
        }
        TrayCommand::NextWallpaper => {
            wallpaper.next_wallpaper();
        }
        TrayCommand::PreviewScreensaver => {
            let _ = screensaver.trigger_preview(cfg, monitors);
        }
        TrayCommand::RestoreTaskbar => {
            cfg.taskbar.hide_native = !cfg.taskbar.hide_native;
            *last_hide_native = cfg.taskbar.hide_native;
            if cfg.taskbar.hide_native {
                hide_native_taskbar();
            } else {
                restore_native_taskbar();
            }
            if dock.sync_monitors(cfg, monitors).unwrap_or(false) {
                *monitors = enumerate_monitors();
            }
            let _ = cfg.save(cfg_path);
        }
        TrayCommand::RestoreAllDefaults => {
            restore_all_defaults(
                now,
                device,
                cfg,
                cfg_path,
                monitors,
                last_hide_native,
                last_backdrop_cfg_key,
                pending_backdrop_refreshes,
                custom_theme_cache,
                hotkey_guard,
                desktop_hook,
                dock,
                widgets,
                wallpaper,
                settings,
                onboarding,
                tiling_overlay,
                battery_engine,
                battery_snap,
                last_battery_rev,
            );
        }
        TrayCommand::CheckUpdates => {
            spawn_update_check(
                cfg.updater.github_repo.clone(),
                upd_tx.clone(),
                wake_hwnd_raw,
                update_check_in_progress.clone(),
            );
        }
        TrayCommand::Exit => {
            *running = false;
        }
    }
}

fn lerp_f32(cur: &mut f32, target: f32, rate: f32) -> bool {
    let diff = (target - *cur).abs();
    if diff > 0.002 {
        *cur += (target - *cur) * rate;
        if (target - *cur).abs() <= 0.002 {
            *cur = target;
            false
        } else {
            true
        }
    } else {
        *cur = target;
        false
    }
}

fn lerp_rgba(cur: &mut [f32; 4], target: [f32; 4], rate: f32) -> bool {
    let mut anim = false;
    for i in 0..4 {
        anim |= lerp_f32(&mut cur[i], target[i], rate);
    }
    anim
}

struct ThemeAnimator {
    tokens: ThemeTokens,
    accent: [f32; 4],
}

impl ThemeAnimator {
    fn new(tokens: ThemeTokens, accent: [f32; 4]) -> Self {
        Self { tokens, accent }
    }

    fn step(&mut self, target: &ThemeTokens, target_accent: [f32; 4], dt: f32) -> bool {
        let rate = 1.0 - (-14.0 * dt.clamp(0.001, 0.05)).exp();
        let mut anim = false;
        self.tokens.id = target.id.clone();
        self.tokens.name = target.name.clone();
        self.tokens.dark = target.dark;
        self.tokens.oled_pure = target.oled_pure;
        anim |= lerp_rgba(&mut self.tokens.tint, target.tint, rate);
        anim |= lerp_rgba(&mut self.tokens.card_tint, target.card_tint, rate);
        anim |= lerp_rgba(&mut self.tokens.specular, target.specular, rate);
        anim |= lerp_rgba(&mut self.tokens.text_primary, target.text_primary, rate);
        anim |= lerp_rgba(&mut self.tokens.text_secondary, target.text_secondary, rate);
        anim |= lerp_rgba(&mut self.tokens.default_accent, target.default_accent, rate);
        anim |= lerp_f32(&mut self.tokens.refraction_strength, target.refraction_strength, rate);
        anim |= lerp_f32(&mut self.tokens.chromatic_strength, target.chromatic_strength, rate);
        anim |= lerp_f32(&mut self.tokens.blur_radius, target.blur_radius, rate);
        anim |= lerp_f32(&mut self.tokens.corner_radius, target.corner_radius, rate);
        anim |= lerp_rgba(&mut self.accent, target_accent, rate);
        anim
    }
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

fn current_clock_signature(_use_24h: bool, show_seconds: bool) -> (u16, u16, u16, u16) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let sec = if show_seconds { st.wSecond } else { 0 };
    (st.wDay, st.wHour, st.wMinute, sec)
}

fn rotate_log_file(log_dir: &Path) {
    let current = log_dir.join("miniglass.log");
    let prev = log_dir.join("miniglass.prev.log");
    if current.exists() {
        let _ = std::fs::remove_file(&prev);
        let _ = std::fs::rename(&current, &prev);
    }
}

struct LogWriterInner {
    log_dir: PathBuf,
    file: Option<std::fs::File>,
    bytes_written: u64,
    max_bytes: u64,
}

#[derive(Clone)]
struct SizeCappedLogWriter {
    inner: Arc<Mutex<LogWriterInner>>,
}

impl SizeCappedLogWriter {
    fn new(log_dir: PathBuf, max_bytes: u64) -> Option<Self> {
        let file = std::fs::File::create(log_dir.join("miniglass.log")).ok()?;
        Some(Self {
            inner: Arc::new(Mutex::new(LogWriterInner {
                log_dir,
                file: Some(file),
                bytes_written: 0,
                max_bytes,
            })),
        })
    }
}

struct SizeCappedLogGuard<'a> {
    inner: &'a Arc<Mutex<LogWriterInner>>,
}

impl Write for SizeCappedLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let Ok(mut st) = self.inner.lock() else {
            return Ok(buf.len());
        };
        if st.max_bytes > 0 && st.bytes_written.saturating_add(buf.len() as u64) > st.max_bytes {
            if let Some(mut f) = st.file.take() {
                let _ = f.flush();
            }
            let prev = st.log_dir.join("miniglass.prev.log");
            let cur = st.log_dir.join("miniglass.log");
            let _ = std::fs::remove_file(&prev);
            let _ = std::fs::rename(&cur, &prev);
            st.file = std::fs::File::create(&cur).ok();
            st.bytes_written = 0;
        }
        let Some(file) = st.file.as_mut() else {
            return Ok(buf.len());
        };
        let written = file.write(buf)?;
        st.bytes_written = st.bytes_written.saturating_add(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let Ok(mut st) = self.inner.lock() else {
            return Ok(());
        };
        if let Some(file) = st.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SizeCappedLogWriter {
    type Writer = SizeCappedLogGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        SizeCappedLogGuard { inner: &self.inner }
    }
}

fn append_crash_log_entry(crash_path: &Path, payload: &str, location: &str) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let entry = format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}] PANIC at {location}: {payload}\n",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    );
    if let Some(parent) = crash_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crash_path)
    {
        let _ = std::io::Write::write_all(&mut file, entry.as_bytes());
        let _ = std::io::Write::flush(&mut file);
    }
}

fn write_panic_crash_log(crash_path: &Path, info: &std::panic::PanicHookInfo<'_>) {
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown location>".to_string());
    append_crash_log_entry(crash_path, &payload, &location);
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

fn sync_battery_engine(
    engine: &mut Option<BatteryEngine>,
    cfg: &MiniGlassConfig,
    is_fullscreen: bool,
) {
    if cfg.battery.enabled {
        if let Some(existing) = engine.as_ref() {
            existing.update_config(cfg.battery.clone());
            existing.set_fullscreen(is_fullscreen);
        } else {
            let started = BatteryEngine::start(cfg.battery.clone());
            started.set_fullscreen(is_fullscreen);
            *engine = Some(started);
        }
    } else if let Some(mut running) = engine.take() {
        running.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_config_changes(
    cfg: &MiniGlassConfig,
    cfg_path: &Path,
    monitors: &mut Vec<MonitorInfo>,
    last_hide_native: &mut bool,
    hotkey_guard: &WinHotkeyGuard,
    desktop_hook: &DesktopContextHookGuard,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    battery_engine: &mut Option<BatteryEngine>,
    is_fullscreen: bool,
) {
    if cfg.taskbar.hide_native != *last_hide_native {
        *last_hide_native = cfg.taskbar.hide_native;
        if cfg.taskbar.hide_native {
            hide_native_taskbar();
        } else {
            restore_native_taskbar();
        }
    }
    hotkey_guard.set_enabled(cfg.launcher.enabled, cfg.launcher.hotkey_mode);
    desktop_hook.set_scope(cfg.context_menu.scope);
    desktop_hook.set_enabled(cfg.context_menu.desktop_enabled && !is_fullscreen);
    sync_battery_engine(battery_engine, cfg, is_fullscreen);
    if dock.sync_monitors(cfg, monitors).unwrap_or(false) {
        *monitors = enumerate_monitors();
    }
    dock.refresh_desktop_window_presence(cfg);
    let _ = widgets.sync_widgets(cfg, monitors);
    let _ = wallpaper.sync_monitors(cfg, monitors);
    if cfg.taskbar.hide_native {
        enforce_native_taskbars_hidden();
    }
    let _ = cfg.save(cfg_path);
}

#[allow(clippy::too_many_arguments)]
fn handle_widget_events(
    events: Vec<WidgetEvent>,
    cfg: &mut MiniGlassConfig,
    cfg_path: &Path,
    monitors: &[MonitorInfo],
    settings: &mut SettingsWindow,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    battery_engine: Option<&BatteryEngine>,
) {
    let mut dirty = false;
    for ev in events {
        match ev {
            WidgetEvent::ConfigureWidget { widget_id, kind } => {
                settings.focus_desktop_widget(&widget_id);
                settings.status_banner = format!("Configuring {} widget", kind.display_name());
                let _ = settings.open_tab(SettingsTab::Widgets, monitors);
            }
            WidgetEvent::ToggleEditMode { enabled } => {
                cfg.widgets.edit_mode = enabled;
                let _ = dock.sync_monitors(cfg, monitors);
                dirty = true;
            }
            WidgetEvent::SetThemeOverride { widget_id, theme } => {
                if let Some(inst) = cfg.widgets.instances.iter_mut().find(|i| i.id == widget_id) {
                    inst.theme_override = theme;
                }
                dirty = true;
            }
            WidgetEvent::RemoveWidget { widget_id } => {
                cfg.widgets.instances.retain(|i| i.id != widget_id);
                let _ = widgets.sync_widgets(cfg, monitors);
                dirty = true;
            }
            WidgetEvent::AddWidget { .. } => {
                let _ = widgets.sync_widgets(cfg, monitors);
                dirty = true;
            }
            WidgetEvent::RefreshBattery => {
                if let Some(engine) = battery_engine {
                    engine.trigger_refresh();
                }
            }
        }
    }
    if dirty {
        widgets.config_dirty = false;
        let _ = cfg.save(cfg_path);
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_launcher_action(
    act: LauncherAction,
    now: Instant,
    device: &RenderDevice,
    cfg: &mut MiniGlassConfig,
    cfg_path: &Path,
    monitors: &mut Vec<MonitorInfo>,
    last_hide_native: &mut bool,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
    custom_theme_cache: &mut CustomThemeCache,
    settings: &mut SettingsWindow,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    wallpaper: &mut WallpaperController,
    screensaver: &mut ScreensaverController,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
) {
    match act {
        LauncherAction::OpenSettings => {
            let _ = settings.open(monitors);
        }
        LauncherAction::OpenLauncherSettings => {
            let _ = settings.open_tab(SettingsTab::Launcher, monitors);
        }
        LauncherAction::ConfigUpdated(new_cfg) => {
            cfg.launcher = new_cfg;
            let _ = cfg.save(cfg_path);
        }
        LauncherAction::EditTileRequest {
            section_id: _,
            tile_id,
        } => {
            settings.status_banner = format!("Edit Launchpad tile {tile_id} directly in Launchpad");
            let _ = settings.open_tab(SettingsTab::Launcher, monitors);
        }
        LauncherAction::AddTileRequest { section_id } => {
            settings.status_banner = format!("Add Launchpad tile to {section_id} directly in Launchpad");
            let _ = settings.open_tab(SettingsTab::Launcher, monitors);
        }
        LauncherAction::RenameSectionRequest { section_id } => {
            settings.status_banner = format!("Manage Launchpad section {section_id} directly in Launchpad");
            let _ = settings.open_tab(SettingsTab::Launcher, monitors);
        }
        LauncherAction::LaunchWidget(action) => {
            cfg.widgets.enabled = true;
            let kind = match action.as_str() {
                "widget:clock_calendar" => Some(WidgetKind::ClockCalendar),
                "widget:media_player" => Some(WidgetKind::MediaPlayer),
                "widget:system_monitor" => Some(WidgetKind::SystemMonitor),
                "widget:todo_notes" => Some(WidgetKind::TodoNotes),
                "widget:calculator" => Some(WidgetKind::Calculator),
                "widget:alarm_stopwatch" => Some(WidgetKind::AlarmStopwatch),
                "widget:battery" => Some(WidgetKind::Battery),
                _ => None,
            };
            if let Some(k) = kind {
                if let Some(existing) = cfg.widgets.instances.iter_mut().find(|i| i.kind == k) {
                    existing.visible = true;
                } else {
                    let (w, h) = k.default_size();
                    let id = next_unique_widget_id(&cfg.widgets.instances);
                    let mon = miniglass_core::cursor_monitor().or_else(|| monitors.first().cloned());
                    let (mon_id, cx, cy) = if let Some(m) = mon {
                        let (x, y) = centered_widget_origin_dip(&m, w, h, cfg.widgets.instances.len());
                        (m.id, x, y)
                    } else {
                        (String::new(), 120, 120)
                    };
                    cfg.widgets.instances.push(WidgetInstanceConfig {
                        id,
                        kind: k,
                        monitor_id: mon_id,
                        x: cx,
                        y: cy,
                        width: w,
                        height: h,
                        opacity: 1.0,
                        theme_override: None,
                        visible: true,
                    });
                }
            }
            let _ = widgets.sync_widgets(cfg, monitors);
            let _ = cfg.save(cfg_path);
        }
        LauncherAction::SystemCommand(cmd) => match cmd.as_str() {
            "restore_taskbar" => {
                cfg.taskbar.hide_native = false;
                *last_hide_native = false;
                restore_native_taskbar();
                if dock.sync_monitors(cfg, monitors).unwrap_or(false) {
                    *monitors = enumerate_monitors();
                }
                let _ = cfg.save(cfg_path);
            }
            "edit_widgets" => {
                cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                let _ = dock.sync_monitors(cfg, monitors);
                let _ = cfg.save(cfg_path);
            }
            "prev_wallpaper" => wallpaper.prev_wallpaper(),
            "next_wallpaper" => wallpaper.next_wallpaper(),
            "screensaver" => {
                let _ = screensaver.trigger_preview(cfg, monitors);
            }
            "theme_liquid" | "theme_matte" | "theme_oled" | "theme_light" => {
                cfg.theme = match cmd.as_str() {
                    "theme_liquid" => ThemeId::LiquidGlass,
                    "theme_matte" => ThemeId::FrostedMatte,
                    "theme_oled" => ThemeId::OledPure,
                    _ => ThemeId::CrystalLight,
                };
                cfg.active_custom_theme = None;
                *custom_theme_cache = None;
                let _ = wallpaper.sync_monitors(cfg, monitors);
                refresh_backdrops_if_changed(
                    now,
                    cfg,
                    device,
                    monitors,
                    wallpaper,
                    dock,
                    widgets,
                    settings,
                    onboarding,
                    tiling_overlay,
                    last_backdrop_cfg_key,
                    pending_backdrop_refreshes,
                );
                let _ = cfg.save(cfg_path);
            }
            other => {
                if let Some(action) = PowerAction::from_id(other) {
                    execute_power_action(action);
                }
            }
        },
        LauncherAction::None => {}
    }
}

fn spawn_update_check(
    repo: String,
    tx: mpsc::Sender<BgUpdateMsg>,
    wake_hwnd_raw: isize,
    in_progress: Arc<AtomicBool>,
) {
    if in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    struct ResetInProgress(Arc<AtomicBool>);
    impl Drop for ResetInProgress {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }

    let reset = ResetInProgress(in_progress);
    let spawn_res = std::thread::Builder::new()
        .name("miniglass-updater".into())
        .spawn(move || {
            let _reset = reset;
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
            if wake_hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(wake_hwnd_raw as *mut std::ffi::c_void),
                        WM_NULL,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
    if spawn_res.is_err() {
        tracing::warn!("Failed to spawn updater thread");
    }
}

fn create_hidden_host_window(
    tx: mpsc::Sender<HostEvent>,
    wm_taskbar_created: u32,
    wm_shell_hook: u32,
    cfg_path: PathBuf,
    shutdown_cfg: Arc<Mutex<MiniGlassConfig>>,
) -> Result<(HWND, Box<HostState>)> {
    let mut state = Box::new(HostState {
        tx,
        wm_taskbar_created,
        wm_shell_hook,
        cfg_path,
        shutdown_cfg,
    });
    let state_ptr = &mut *state as *mut HostState as isize;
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
            Some(state_ptr as *const _),
        )?;
        Ok((hwnd, state))
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
    if !ptr.is_null() {
        let st = &*ptr;
        if st.wm_taskbar_created != 0 && msg == st.wm_taskbar_created {
            let _ = st.tx.send(HostEvent::TaskbarCreated);
            return LRESULT(0);
        }
        if st.wm_shell_hook != 0 && msg == st.wm_shell_hook {
            if wparam.0 == HSHELL_FLASH {
                let _ = st.tx.send(HostEvent::WindowFlashing(lparam.0));
            }
            return LRESULT(0);
        }
        if msg == WM_CLIPBOARDUPDATE {
            let _ = st.tx.send(HostEvent::ClipboardUpdated);
            return LRESULT(0);
        }
        if msg == WM_POWERBROADCAST {
            let _ = st.tx.send(HostEvent::PowerStatusChanged);
            if wparam.0 == PBT_APMSUSPEND {
                let _ = st.tx.send(HostEvent::PowerSuspend);
            } else if matches!(wparam.0, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC) {
                let _ = st.tx.send(HostEvent::DisplayChanged);
            }
        }
        if msg == WM_HOTKEY {
            let dir = match wparam.0 as i32 {
                HOTKEY_TILE_LEFT => Some(TilingDirection::Left),
                HOTKEY_TILE_RIGHT => Some(TilingDirection::Right),
                HOTKEY_TILE_UP => Some(TilingDirection::Up),
                HOTKEY_TILE_DOWN => Some(TilingDirection::Down),
                _ => None,
            };
            if let Some(dir) = dir {
                let _ = st.tx.send(HostEvent::TilingArrow(dir));
                return LRESULT(0);
            }
        }
        if msg == WM_OPEN_SETTINGS {
            let _ = st.tx.send(HostEvent::OpenSettings);
            return LRESULT(0);
        }
        if msg == WM_DISPLAYCHANGE || msg == WM_DPICHANGED {
            let _ = st.tx.send(HostEvent::DisplayChanged);
        }
        if msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETWORKAREA.0 as usize {
            let _ = st.tx.send(HostEvent::WorkAreaChanged);
        }
        if (msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETDESKWALLPAPER.0 as usize)
            || msg == WM_THEMECHANGED
        {
            let _ = st.tx.send(HostEvent::WallpaperChanged);
        }
        if msg == WM_SETTINGCHANGE || msg == WM_THEMECHANGED {
            let _ = st.tx.send(HostEvent::ThemeSettingChanged);
        }
        if msg == WM_TRAY_CALLBACK {
            let event = (lparam.0 & 0xFFFF) as u32;
            if matches!(
                event,
                WM_RBUTTONUP | WM_LBUTTONUP | WM_CONTEXTMENU | WM_LBUTTONDBLCLK
            ) {
                let _ = st.tx.send(HostEvent::TrayClick(event));
            }
            return LRESULT(0);
        }
    }

    if msg == WM_QUERYENDSESSION {
        return LRESULT(1);
    }
    if msg == WM_ENDSESSION {
        if wparam.0 != 0 {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
            if let Some(st) = ptr.as_ref() {
                if let Ok(guard) = st.shutdown_cfg.try_lock() {
                    let _ = guard.save(&st.cfg_path);
                }
            }
            remove_all_reserved_appbars();
            restore_native_taskbar();
        }
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NativeWallpaperSig {
    path: String,
    file_stamp: Option<(u64, u128)>,
    transcoded_stamp: Option<(u64, u128)>,
}

fn file_stamp(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), modified))
}

fn native_wallpaper_signature() -> NativeWallpaperSig {
    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    let path = if ok {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    } else {
        String::new()
    };
    let file_stamp_val = if path.is_empty() {
        None
    } else {
        file_stamp(Path::new(&path))
    };
    let transcoded_stamp = std::env::var_os("APPDATA").and_then(|appdata| {
        let p = PathBuf::from(appdata).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
        file_stamp(&p)
    });
    NativeWallpaperSig {
        path,
        file_stamp: file_stamp_val,
        transcoded_stamp,
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_clean_backdrops(
    cfg: &MiniGlassConfig,
    device: &RenderDevice,
    monitors: &[MonitorInfo],
    wallpaper: &WallpaperController,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
) -> bool {
    let mbs = if cfg.wallpaper.enabled {
        wallpaper.monitor_backdrops()
    } else {
        load_native_wallpaper_backdrops(device, monitors)
    };
    if mbs.is_empty() {
        return false;
    }
    dock.apply_monitor_backdrops(cfg, &mbs);
    widgets.apply_monitor_backdrops(&mbs);
    settings.apply_monitor_backdrops(&mbs);
    onboarding.apply_monitor_backdrops(&mbs);
    tiling_overlay.apply_monitor_backdrops(&mbs);
    true
}

fn schedule_backdrop_refresh(
    queue: &mut Vec<Instant>,
    now: Instant,
    with_fade_followup: bool,
) {
    let push_coalesced = |q: &mut Vec<Instant>, target: Instant, window_ms: u64| {
        if !q.iter().any(|&t| {
            t.saturating_duration_since(target) < Duration::from_millis(window_ms)
                && target.saturating_duration_since(t) < Duration::from_millis(window_ms)
        }) {
            q.push(target);
        }
    };
    let first = now + Duration::from_millis(if with_fade_followup { 30 } else { 20 });
    push_coalesced(queue, first, 25);
    if with_fade_followup {
        push_coalesced(queue, now + Duration::from_millis(260), 80);
        push_coalesced(queue, now + Duration::from_millis(620), 80);
    }
    queue.sort();
    queue.truncate(3);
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

fn sync_tiling_hotkeys(host_hwnd: HWND, enabled: bool, registered: &mut bool) {
    if host_hwnd.0.is_null() || enabled == *registered {
        return;
    }
    let bindings = [
        (HOTKEY_TILE_LEFT, VK_LEFT.0 as u32),
        (HOTKEY_TILE_RIGHT, VK_RIGHT.0 as u32),
        (HOTKEY_TILE_UP, VK_UP.0 as u32),
        (HOTKEY_TILE_DOWN, VK_DOWN.0 as u32),
    ];
    if enabled {
        let mods = HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
        for (id, vk) in bindings {
            unsafe {
                if let Err(err) = RegisterHotKey(host_hwnd, id, mods, vk) {
                    tracing::debug!("Could not register tiling hotkey id={id} vk={vk}: {err}");
                }
            }
        }
        *registered = true;
    } else {
        for (id, _) in bindings {
            unsafe {
                let _ = UnregisterHotKey(host_hwnd, id);
            }
        }
        *registered = false;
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
    fn backdrop_refresh_schedule_deduplicates_and_keeps_fade_followup() {
        let base = Instant::now();
        let mut q = Vec::new();
        schedule_backdrop_refresh(&mut q, base, true);
        assert_eq!(q.len(), 3);
        assert_eq!(q[0], base + Duration::from_millis(30));
        assert_eq!(q[1], base + Duration::from_millis(260));
        assert_eq!(q[2], base + Duration::from_millis(620));

        // Duplicate call within coalescing window keeps queue bounded cleanly.
        schedule_backdrop_refresh(&mut q, base + Duration::from_millis(10), true);
        assert_eq!(q.len(), 3);
    }

    #[test]
    fn log_rotation_moves_current_to_prev_and_replaces_old_prev() {
        let dir = std::env::temp_dir().join("miniglass_log_rotation_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let cur = dir.join("miniglass.log");
        let prev = dir.join("miniglass.prev.log");
        std::fs::write(&cur, "session-1").unwrap();
        rotate_log_file(&dir);
        assert!(!cur.exists());
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "session-1");

        std::fs::write(&cur, "session-2").unwrap();
        rotate_log_file(&dir);
        assert!(!cur.exists());
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "session-2");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_capped_log_writer_rotates_when_limit_exceeded() {
        let dir = std::env::temp_dir().join("miniglass_size_capped_log_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let writer = SizeCappedLogWriter::new(dir.clone(), 10).unwrap();
        {
            use tracing_subscriber::fmt::MakeWriter;
            let mut w = writer.make_writer();
            w.write_all(b"12345678").unwrap();
            w.write_all(b"abcdef").unwrap();
            w.flush().unwrap();
        }
        drop(writer);

        assert_eq!(
            std::fs::read_to_string(dir.join("miniglass.prev.log")).unwrap(),
            "12345678"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("miniglass.log")).unwrap(),
            "abcdef"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_log_appends_timestamped_entries() {
        let dir = std::env::temp_dir().join("miniglass_crash_log_test");
        let _ = std::fs::remove_dir_all(&dir);
        let crash_path = dir.join("miniglass-crash.log");

        append_crash_log_entry(&crash_path, "boom-1", "src/main.rs:42:5");
        append_crash_log_entry(&crash_path, "boom-2", "src/dock.rs:99:1");
        let contents = std::fs::read_to_string(&crash_path).unwrap();
        assert!(contents.contains("PANIC at src/main.rs:42:5: boom-1"));
        assert!(contents.contains("PANIC at src/dock.rs:99:1: boom-2"));
        assert_eq!(contents.lines().count(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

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
    fn target_tokens_respect_custom_theme_schedule_and_battery_policy() {
        let mut cfg = MiniGlassConfig {
            theme: ThemeId::LiquidGlass,
            active_custom_theme: Some("aurora".into()),
            ..Default::default()
        };
        cfg.automation.theme_schedule_mode = ThemeScheduleMode::Manual;

        let mut custom = ThemeTokens::from_preset(ThemeId::FrostedMatte);
        custom.id = "aurora".into();
        custom.name = "Aurora".into();
        custom.blur_radius = 24.0;

        let ac_battery = SystemBatteryStatus {
            has_battery: true,
            percent: 80,
            ac_online: true,
            is_charging: false,
            battery_saver: false,
            remaining_secs: None,
            power_mode: miniglass_core::PowerPerformanceMode::Balanced,
            ..Default::default()
        };

        let (tokens, policy) = resolve_target_tokens_with_loader(
            &cfg,
            14,
            Some(true),
            ac_battery,
            |_| custom.clone(),
        );
        assert_eq!(tokens.id, "aurora");
        assert!(!policy.active);
        assert_eq!(tokens.blur_radius, 24.0);

        // Battery saver with reduce_blur + override_theme overrides custom theme without mutating cfg
        cfg.automation.battery_saver_enabled = true;
        cfg.automation.battery_reduce_blur = true;
        cfg.automation.battery_pause_wallpaper_rotation = true;
        cfg.automation.battery_target_theme = Some(ThemeId::OledPure);

        let on_battery = SystemBatteryStatus {
            ac_online: false,
            ..ac_battery
        };
        let (bat_tokens, bat_policy) = resolve_target_tokens_with_loader(
            &cfg,
            14,
            Some(true),
            on_battery,
            |_| custom.clone(),
        );
        assert!(bat_policy.active);
        assert!(bat_policy.pause_wallpaper_rotation);
        assert!(bat_policy.reduce_blur);
        assert_eq!(bat_tokens.id, ThemeTokens::from_preset(ThemeId::OledPure).id);
        assert!(bat_tokens.blur_radius <= 8.0);
        assert_eq!(cfg.theme, ThemeId::LiquidGlass);
        assert_eq!(cfg.active_custom_theme.as_deref(), Some("aurora"));

        // Without override_theme, reduce_blur lowers custom blur radius safely
        cfg.automation.battery_target_theme = None;
        let (reduced_custom, _) = resolve_target_tokens_with_loader(
            &cfg,
            14,
            Some(true),
            on_battery,
            |_| custom.clone(),
        );
        assert_eq!(reduced_custom.id, "aurora");
        assert!(reduced_custom.blur_radius < custom.blur_radius);
        assert!(reduced_custom.blur_radius <= 8.0);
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
