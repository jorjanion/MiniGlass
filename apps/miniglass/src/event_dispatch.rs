use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_NULL};

use miniglass_battery::{build_hardware_diagnostics_report, BatteryEngine};
use miniglass_core::diagnostics::export_diagnostics_zip_with_hardware;
use miniglass_core::i18n::tr;
use miniglass_core::{
    enforce_native_taskbars_hidden, enumerate_monitors, execute_power_action, hide_native_taskbar,
    open_windows_bluetooth_settings, open_windows_network_settings, open_windows_power_settings,
    restore_native_taskbar, BatterySnapshot, ConnectivityService, DockWidgetKind, MiniGlassConfig,
    MonitorInfo, PowerAction, ThemeId, WidgetInstanceConfig, WidgetKind,
};
use miniglass_dock::{DockController, DockEvent};
use miniglass_launcher::win_hook::WinHotkeyGuard;
use miniglass_launcher::{LauncherAction, LauncherController, OpenWindowEntry};
use miniglass_render::{GlassMenuTheme, RenderDevice};
use miniglass_screensaver::ScreensaverController;
use miniglass_updater::{check_latest_release, download_and_verify};
use miniglass_wallpaper::WallpaperController;
use miniglass_widgets::{
    centered_widget_origin_dip, next_unique_widget_id, WidgetEvent, WidgetsController,
};

use crate::desktop_menu::DesktopContextHookGuard;
use crate::onboarding::OnboardingWindow;
use crate::settings_ui::{SettingsEvent, SettingsTab, SettingsWindow};
use crate::theme_runtime::{
    apply_clean_backdrops, refresh_backdrops_if_changed, schedule_backdrop_refresh,
    BackdropCfgKey, CustomThemeCache, ThemeAnimator,
};
use crate::tiling_overlay::TilingOverlay;
use crate::tray::{TrayCommand, TrayIcon};

pub(crate) enum BgUpdateMsg {
    Checked(String),
    Downloaded { version: String, pkg: PathBuf },
    Error(String),
}

/// Groups the shared mutable runtime state passed across event dispatchers.
pub(crate) struct AppContext<'a> {
    pub device: &'a Arc<RenderDevice>,
    pub cfg: &'a mut MiniGlassConfig,
    pub cfg_path: &'a Path,
    pub monitors: &'a mut Vec<MonitorInfo>,
    pub last_hide_native: &'a mut bool,
    pub last_backdrop_cfg_key: &'a mut BackdropCfgKey,
    pub pending_backdrop_refreshes: &'a mut Vec<Instant>,
    pub custom_theme_cache: &'a mut CustomThemeCache,
    pub hotkey_guard: &'a WinHotkeyGuard,
    pub desktop_hook: &'a DesktopContextHookGuard,
    pub dock: &'a mut DockController,
    pub launcher: &'a mut LauncherController,
    pub widgets: &'a mut WidgetsController,
    pub wallpaper: &'a mut WallpaperController,
    pub screensaver: &'a mut ScreensaverController,
    pub settings: &'a mut SettingsWindow,
    pub onboarding: &'a mut OnboardingWindow,
    pub tiling_overlay: &'a mut TilingOverlay,
    pub battery_engine: &'a mut Option<BatteryEngine>,
    pub battery_snap: &'a mut BatterySnapshot,
    pub last_battery_rev: &'a mut u64,
    pub upd_tx: &'a mpsc::Sender<BgUpdateMsg>,
    pub wake_hwnd_raw: isize,
    pub update_check_in_progress: &'a Arc<AtomicBool>,
    pub running: &'a mut bool,
}

impl AppContext<'_> {
    pub(crate) fn refresh_backdrops_if_changed(&mut self, now: Instant) {
        refresh_backdrops_if_changed(
            now,
            self.cfg,
            self.device,
            self.monitors,
            self.wallpaper,
            self.dock,
            self.widgets,
            self.settings,
            self.onboarding,
            self.tiling_overlay,
            self.last_backdrop_cfg_key,
            self.pending_backdrop_refreshes,
        );
    }

    pub(crate) fn apply_config_changes(&mut self, any_fullscreen: bool) {
        apply_config_changes(
            self.cfg,
            self.cfg_path,
            self.monitors,
            self.last_hide_native,
            self.hotkey_guard,
            self.desktop_hook,
            self.dock,
            self.widgets,
            self.wallpaper,
            self.battery_engine,
            any_fullscreen,
        );
    }
}

pub(crate) fn sync_launcher_open_windows(
    dock: &DockController,
    launcher: &mut LauncherController,
) {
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

pub(crate) fn sync_battery_engine(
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
pub(crate) fn apply_config_changes(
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
    hotkey_guard.set_screenclip_fallback(cfg.taskbar.hide_native);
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

pub(crate) fn restore_all_defaults(app: &mut AppContext<'_>, now: Instant) {
    *app.custom_theme_cache = None;
    app.cfg.restore_windows_defaults();
    *app.last_hide_native = false;
    *app.last_backdrop_cfg_key = (
        app.cfg.wallpaper.enabled,
        app.cfg.theme,
        app.cfg.wallpaper.pack_mode,
        app.cfg.wallpaper.folder_path.clone(),
    );
    restore_native_taskbar();
    app.hotkey_guard
        .set_enabled(false, app.cfg.launcher.hotkey_mode);
    app.hotkey_guard.set_screenclip_fallback(false);
    app.desktop_hook.set_enabled(false);
    sync_battery_engine(app.battery_engine, app.cfg, false);
    *app.battery_snap = BatterySnapshot::default();
    *app.last_battery_rev = 0;
    if app.dock.sync_monitors(app.cfg, app.monitors).unwrap_or(false) {
        *app.monitors = enumerate_monitors();
    }
    let _ = app.widgets.sync_widgets(app.cfg, app.monitors);
    let _ = app.wallpaper.sync_monitors(app.cfg, app.monitors);
    let _ = app.cfg.save(app.cfg_path);
    if !apply_clean_backdrops(
        app.cfg,
        app.device,
        app.monitors,
        app.wallpaper,
        app.dock,
        app.widgets,
        app.settings,
        app.onboarding,
        app.tiling_overlay,
    ) && !app.cfg.wallpaper.enabled
    {
        schedule_backdrop_refresh(app.pending_backdrop_refreshes, now, false);
    }
}

pub(crate) fn handle_settings_event(
    app: &mut AppContext<'_>,
    ev: SettingsEvent,
    now: Instant,
    any_fullscreen: bool,
) {
    match ev {
        SettingsEvent::ConfigChanged => {
            if app.cfg.wallpaper.rotation_paused && app.cfg.wallpaper.pinned_wallpaper.is_none() {
                app.cfg.wallpaper.pinned_wallpaper = app
                    .wallpaper
                    .current_wallpaper_path()
                    .map(miniglass_core::WallpaperConfig::wallpaper_key);
            }
            *app.custom_theme_cache = None;
            app.apply_config_changes(any_fullscreen);
            if !app.cfg.battery.enabled {
                *app.battery_snap = BatterySnapshot::default();
                *app.last_battery_rev = 0;
            }
            app.refresh_backdrops_if_changed(now);
        }
        SettingsEvent::RestoreTaskbarNow => {
            app.cfg.taskbar.hide_native = false;
            *app.last_hide_native = false;
            restore_native_taskbar();
            let _ = app.cfg.save(app.cfg_path);
        }
        SettingsEvent::RestoreAllDefaults => {
            restore_all_defaults(app, now);
        }
        SettingsEvent::CheckUpdatesNow => {
            app.settings.status_banner = "Checking GitHub Releases...".into();
            spawn_update_check(
                app.cfg.updater.github_repo.clone(),
                app.upd_tx.clone(),
                app.wake_hwnd_raw,
                app.update_check_in_progress.clone(),
            );
        }
        SettingsEvent::PreviewScreensaver => {
            let _ = app.screensaver.trigger_preview(app.cfg, app.monitors);
        }
        SettingsEvent::PrevWallpaper => {
            app.wallpaper.prev_wallpaper();
            if app.cfg.wallpaper.rotation_paused {
                app.cfg.wallpaper.pinned_wallpaper = app
                    .wallpaper
                    .current_wallpaper_path()
                    .map(miniglass_core::WallpaperConfig::wallpaper_key);
                let _ = app.cfg.save(app.cfg_path);
            }
        }
        SettingsEvent::NextWallpaper => {
            app.wallpaper.next_wallpaper();
            if app.cfg.wallpaper.rotation_paused {
                app.cfg.wallpaper.pinned_wallpaper = app
                    .wallpaper
                    .current_wallpaper_path()
                    .map(miniglass_core::WallpaperConfig::wallpaper_key);
                let _ = app.cfg.save(app.cfg_path);
            }
        }
        SettingsEvent::SelectWallpaper(idx) => {
            if app.wallpaper.select_wallpaper(idx) && app.cfg.wallpaper.rotation_paused {
                app.cfg.wallpaper.pinned_wallpaper = app
                    .wallpaper
                    .current_wallpaper_path()
                    .map(miniglass_core::WallpaperConfig::wallpaper_key);
                let _ = app.cfg.save(app.cfg_path);
            }
        }
        SettingsEvent::SyncOnlineWallpaperPack => {
            let pack_theme = match app.cfg.wallpaper.pack_mode {
                miniglass_core::config::WallpaperPackMode::ThemePack(id) => id,
                _ => app.cfg.theme,
            };
            app.wallpaper.sync_theme_pack(pack_theme);
            app.settings.status_banner = format!(
                "Syncing {} online wallpaper pack...",
                pack_theme.display_name()
            );
        }
        SettingsEvent::RefreshBattery => {
            if let Some(engine) = app.battery_engine {
                engine.trigger_refresh();
                app.settings.status_banner = "Scanning wireless peripherals...".into();
            } else {
                app.settings.status_banner = "Enable Peripheral Batteries engine first".into();
            }
        }
        SettingsEvent::ExportBatteryDiagnostics => {
            let report = build_hardware_diagnostics_report(&app.battery_snap.devices);
            let diag_path = MiniGlassConfig::config_dir().join("battery_diagnostics.md");
            match std::fs::write(&diag_path, report) {
                Ok(()) => {
                    app.settings.status_banner = format!("Saved {}", diag_path.display());
                }
                Err(err) => {
                    app.settings.status_banner = format!("Diagnostics export failed: {err}");
                }
            }
        }
        SettingsEvent::ExportDiagnosticsZip(path) => {
            let hw_report = build_hardware_diagnostics_report(&app.battery_snap.devices);
            match export_diagnostics_zip_with_hardware(
                &path,
                app.cfg,
                &MiniGlassConfig::config_dir(),
                Some(app.settings.diagnostics()),
                Some(&hw_report),
            ) {
                Ok(()) => {
                    app.settings.status_banner = format!(
                        "{}: {}",
                        tr(app.cfg.language, "diagnostics.exported"),
                        path.display()
                    );
                }
                Err(err) => {
                    app.settings.status_banner = format!(
                        "{}: {err}",
                        tr(app.cfg.language, "diagnostics.export_failed")
                    );
                }
            }
        }
        SettingsEvent::OpenLaunchpadEdit => {
            app.settings.close();
            sync_launcher_open_windows(app.dock, app.launcher);
            let _ = app.launcher.open_in_edit_mode(app.cfg, None);
        }
        SettingsEvent::QuitApp => {
            *app.running = false;
        }
        SettingsEvent::None => {}
    }
}

pub(crate) struct DockEventExtras<'a> {
    pub tray: &'a TrayIcon,
    pub theme_anim: &'a ThemeAnimator,
    pub last_tray_menu_closed: &'a mut Instant,
    pub connectivity_svc: &'a ConnectivityService,
    pub any_fullscreen: bool,
}

pub(crate) fn handle_dock_events(
    app: &mut AppContext<'_>,
    events: Vec<DockEvent>,
    now: Instant,
    extras: &mut DockEventExtras<'_>,
) {
    let tray = extras.tray;
    let theme_anim = extras.theme_anim;
    let last_tray_menu_closed = &mut *extras.last_tray_menu_closed;
    let connectivity_svc = extras.connectivity_svc;
    let any_fullscreen = extras.any_fullscreen;
    for ev in events {
        if miniglass_dock::apply_dock_event(app.cfg, &ev) {
            if app.dock.sync_monitors(app.cfg, app.monitors).unwrap_or(false) {
                *app.monitors = enumerate_monitors();
            }
            let _ = app.cfg.save(app.cfg_path);
        }
        match ev {
            DockEvent::OpenLauncher(mon_id) => {
                app.dock.close_all_popups();
                sync_launcher_open_windows(app.dock, app.launcher);
                let _ = app.launcher.toggle(app.cfg, Some(&mon_id));
            }
            DockEvent::OpenSettings => {
                app.dock.close_all_popups();
                let _ = app.settings.toggle(app.monitors);
            }
            DockEvent::EditPinnedApp { id, index } => {
                app.settings.focus_dock_pinned_app(index);
                app.settings.status_banner =
                    format!("Reorder or manage pinned app #{} ({id})", index + 1);
                let _ = app.settings.open_tab(SettingsTab::Dock, app.monitors);
            }
            DockEvent::ConfigureDockWidget {
                monitor_id,
                widget_id,
                kind,
            } => {
                if kind == DockWidgetKind::Battery {
                    let _ = app.settings.open_tab(SettingsTab::Battery, app.monitors);
                } else {
                    app.settings.select_monitor_by_id(&monitor_id, app.monitors);
                    app.settings.focus_dock_widget(&widget_id);
                    app.settings.status_banner =
                        format!("Configuring {} on {}", kind.display_name(), monitor_id);
                    let _ = app.settings.open_tab(SettingsTab::Dock, app.monitors);
                }
            }
            DockEvent::AddCustomDockButton { monitor_id } => {
                app.settings.select_monitor_by_id(&monitor_id, app.monitors);
                app.settings.status_banner =
                    format!("Click '+ Add Custom Shortcut' to add a button for {monitor_id}");
                let _ = app.settings.open_tab(SettingsTab::Dock, app.monitors);
            }
            DockEvent::CloseAppWindow { .. } => {
                app.dock.refresh_running_windows();
                if app.launcher.is_open() {
                    sync_launcher_open_windows(app.dock, app.launcher);
                }
                app.dock.refresh_desktop_window_presence(app.cfg);
            }
            DockEvent::OpenContextMenu
                if last_tray_menu_closed.elapsed() >= Duration::from_millis(180) =>
            {
                let menu_theme = GlassMenuTheme {
                    tokens: theme_anim.tokens.clone(),
                    accent: theme_anim.accent,
                    opacity: app.cfg.glass.effective_popups(),
                };
                if let Some(cmd) = tray.show_context_menu(
                    app.device,
                    &menu_theme,
                    app.cfg.taskbar.hide_native,
                    app.cfg.widgets.edit_mode,
                    app.cfg.wallpaper.rotation_paused,
                    app.cfg.language,
                ) {
                    apply_tray_command(app, cmd, now);
                    if !app.cfg.battery.enabled && app.battery_snap.engine_running {
                        *app.battery_snap = BatterySnapshot::default();
                        *app.last_battery_rev = 0;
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
                if let Some(engine) = app.battery_engine {
                    engine.trigger_refresh();
                }
            }
            DockEvent::OpenBatterySettings => {
                app.dock.close_all_popups();
                let _ = app.settings.open_tab(SettingsTab::Battery, app.monitors);
            }
            DockEvent::MoveBatteryDevice { .. }
            | DockEvent::ToggleBatteryDeviceMute { .. }
            | DockEvent::ToggleBatteryDeviceHidden { .. }
            | DockEvent::UnhideAllBatteryDevices => {
                sync_battery_engine(app.battery_engine, app.cfg, any_fullscreen);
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
                app.dock.close_all_popups();
                open_windows_network_settings();
            }
            DockEvent::OpenWindowsBluetoothSettings => {
                app.dock.close_all_popups();
                open_windows_bluetooth_settings();
            }
            DockEvent::OpenWindowsPowerSettings => {
                app.dock.close_all_popups();
                open_windows_power_settings();
            }
            DockEvent::PowerAction(action) => {
                app.dock.close_all_popups();
                execute_power_action(action);
            }
        }
    }
}

pub(crate) fn apply_tray_command(app: &mut AppContext<'_>, cmd: TrayCommand, now: Instant) {
    match cmd {
        TrayCommand::OpenLauncher => {
            sync_launcher_open_windows(app.dock, app.launcher);
            let _ = app.launcher.toggle(app.cfg, None);
        }
        TrayCommand::OpenSettings => {
            let _ = app.settings.open(app.monitors);
        }
        TrayCommand::ToggleWidgetEdit => {
            app.cfg.widgets.edit_mode = !app.cfg.widgets.edit_mode;
            let _ = app.dock.sync_monitors(app.cfg, app.monitors);
            let _ = app.cfg.save(app.cfg_path);
        }
        TrayCommand::NextWallpaper => {
            app.wallpaper.next_wallpaper();
            if app.cfg.wallpaper.rotation_paused {
                app.cfg.wallpaper.pinned_wallpaper = app
                    .wallpaper
                    .current_wallpaper_path()
                    .map(miniglass_core::WallpaperConfig::wallpaper_key);
                let _ = app.cfg.save(app.cfg_path);
            }
        }
        TrayCommand::TogglePauseWallpaperRotation => {
            app.cfg.wallpaper.rotation_paused = !app.cfg.wallpaper.rotation_paused;
            app.cfg.wallpaper.pinned_wallpaper = if app.cfg.wallpaper.rotation_paused {
                app.wallpaper
                    .current_wallpaper_path()
                    .map(miniglass_core::WallpaperConfig::wallpaper_key)
            } else {
                None
            };
            let _ = app.cfg.save(app.cfg_path);
        }
        TrayCommand::PreviewScreensaver => {
            let _ = app.screensaver.trigger_preview(app.cfg, app.monitors);
        }
        TrayCommand::RestoreTaskbar => {
            app.cfg.taskbar.hide_native = !app.cfg.taskbar.hide_native;
            *app.last_hide_native = app.cfg.taskbar.hide_native;
            if app.cfg.taskbar.hide_native {
                hide_native_taskbar();
            } else {
                restore_native_taskbar();
            }
            if app.dock.sync_monitors(app.cfg, app.monitors).unwrap_or(false) {
                *app.monitors = enumerate_monitors();
            }
            let _ = app.cfg.save(app.cfg_path);
        }
        TrayCommand::RestoreAllDefaults => {
            restore_all_defaults(app, now);
        }
        TrayCommand::CheckUpdates => {
            spawn_update_check(
                app.cfg.updater.github_repo.clone(),
                app.upd_tx.clone(),
                app.wake_hwnd_raw,
                app.update_check_in_progress.clone(),
            );
        }
        TrayCommand::Exit => {
            *app.running = false;
        }
    }
}

pub(crate) fn handle_widget_events(app: &mut AppContext<'_>, events: Vec<WidgetEvent>) {
    let mut dirty = false;
    for ev in events {
        match ev {
            WidgetEvent::ConfigureWidget { widget_id, kind } => {
                app.settings.focus_desktop_widget(&widget_id);
                app.settings.status_banner = format!("Configuring {} widget", kind.display_name());
                let _ = app.settings.open_tab(SettingsTab::Widgets, app.monitors);
            }
            WidgetEvent::ToggleEditMode { enabled } => {
                app.cfg.widgets.edit_mode = enabled;
                let _ = app.dock.sync_monitors(app.cfg, app.monitors);
                dirty = true;
            }
            WidgetEvent::SetThemeOverride { widget_id, theme } => {
                if let Some(inst) = app
                    .cfg
                    .widgets
                    .instances
                    .iter_mut()
                    .find(|i| i.id == widget_id)
                {
                    inst.theme_override = theme;
                }
                dirty = true;
            }
            WidgetEvent::RemoveWidget { widget_id } => {
                app.cfg.widgets.instances.retain(|i| i.id != widget_id);
                let _ = app.widgets.sync_widgets(app.cfg, app.monitors);
                dirty = true;
            }
            WidgetEvent::AddWidget { .. } => {
                let _ = app.widgets.sync_widgets(app.cfg, app.monitors);
                dirty = true;
            }
            WidgetEvent::RefreshBattery => {
                if let Some(engine) = app.battery_engine.as_ref() {
                    engine.trigger_refresh();
                }
            }
        }
    }
    if dirty {
        app.widgets.config_dirty = false;
        let _ = app.cfg.save(app.cfg_path);
    }
}

pub(crate) fn handle_launcher_action(
    app: &mut AppContext<'_>,
    act: LauncherAction,
    now: Instant,
) {
    match act {
        LauncherAction::OpenSettings => {
            let _ = app.settings.open(app.monitors);
        }
        LauncherAction::OpenLauncherSettings => {
            let _ = app.settings.open_tab(SettingsTab::Launcher, app.monitors);
        }
        LauncherAction::ConfigUpdated(new_cfg) => {
            app.cfg.launcher = new_cfg;
            let _ = app.cfg.save(app.cfg_path);
        }
        LauncherAction::LaunchWidget(action) => {
            app.cfg.widgets.enabled = true;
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
                if let Some(existing) = app.cfg.widgets.instances.iter_mut().find(|i| i.kind == k) {
                    existing.visible = true;
                } else {
                    let (w, h) = k.default_size();
                    let id = next_unique_widget_id(&app.cfg.widgets.instances);
                    let mon =
                        miniglass_core::cursor_monitor().or_else(|| app.monitors.first().cloned());
                    let (mon_id, cx, cy) = if let Some(m) = mon {
                        let (x, y) =
                            centered_widget_origin_dip(&m, w, h, app.cfg.widgets.instances.len());
                        (m.id, x, y)
                    } else {
                        (String::new(), 120, 120)
                    };
                    app.cfg.widgets.instances.push(WidgetInstanceConfig {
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
            let _ = app.widgets.sync_widgets(app.cfg, app.monitors);
            let _ = app.cfg.save(app.cfg_path);
        }
        LauncherAction::SystemCommand(cmd) => match cmd.as_str() {
            "restore_taskbar" => {
                app.cfg.taskbar.hide_native = false;
                *app.last_hide_native = false;
                restore_native_taskbar();
                if app.dock.sync_monitors(app.cfg, app.monitors).unwrap_or(false) {
                    *app.monitors = enumerate_monitors();
                }
                let _ = app.cfg.save(app.cfg_path);
            }
            "edit_widgets" => {
                app.cfg.widgets.edit_mode = !app.cfg.widgets.edit_mode;
                let _ = app.dock.sync_monitors(app.cfg, app.monitors);
                let _ = app.cfg.save(app.cfg_path);
            }
            "prev_wallpaper" => {
                app.wallpaper.prev_wallpaper();
                if app.cfg.wallpaper.rotation_paused {
                    app.cfg.wallpaper.pinned_wallpaper = app
                        .wallpaper
                        .current_wallpaper_path()
                        .map(miniglass_core::WallpaperConfig::wallpaper_key);
                    let _ = app.cfg.save(app.cfg_path);
                }
            }
            "next_wallpaper" => {
                app.wallpaper.next_wallpaper();
                if app.cfg.wallpaper.rotation_paused {
                    app.cfg.wallpaper.pinned_wallpaper = app
                        .wallpaper
                        .current_wallpaper_path()
                        .map(miniglass_core::WallpaperConfig::wallpaper_key);
                    let _ = app.cfg.save(app.cfg_path);
                }
            }
            "screensaver" => {
                let _ = app.screensaver.trigger_preview(app.cfg, app.monitors);
            }
            "theme_liquid" | "theme_matte" | "theme_oled" | "theme_light" => {
                app.cfg.theme = match cmd.as_str() {
                    "theme_liquid" => ThemeId::LiquidGlass,
                    "theme_matte" => ThemeId::FrostedMatte,
                    "theme_oled" => ThemeId::OledPure,
                    _ => ThemeId::CrystalLight,
                };
                app.cfg.active_custom_theme = None;
                *app.custom_theme_cache = None;
                let _ = app.wallpaper.sync_monitors(app.cfg, app.monitors);
                app.refresh_backdrops_if_changed(now);
                let _ = app.cfg.save(app.cfg_path);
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

pub(crate) fn spawn_update_check(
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
