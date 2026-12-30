use std::sync::atomic::Ordering;

use miniglass_core::autostart::set_autostart;
use miniglass_core::config::{
    ContextMenuConfig, DockStackConfig, LauncherHotkeyMode, WallpaperPackMode,
};
use miniglass_core::i18n::tr;
use miniglass_core::profiles::sanitize_imported_config;
use miniglass_core::{
    delete_profile, export_config_to, glass_presets_for_theme, import_config_from,
    import_windows_pinned_taskbar_apps, list_profiles, list_user_themes, load_profile,
    profile_slug, recommended_glass_preset, resolve_theme_tokens, save_user_theme_json,
    user_themes_dir, AccentMode, BatteryConfig, CustomDockButton, DockConfig, DockWidgetKind,
    DockZone, GlassOpacityConfig, LauncherConfig, MiniGlassConfig, MonitorInfo, ScreensaverConfig,
    UpdaterConfig, WallpaperConfig, WidgetInstanceConfig, WidgetsConfig,
};
use miniglass_widgets::{centered_widget_origin_dip, next_unique_widget_id};

use super::state::{
    active_dock_monitor_cfg, consensus_position, consensus_visibility, format_profile_display_name,
    format_wallpaper_label, is_builtin_profile, mutate_dock_monitor_cfg, next_dock_position,
    next_dock_visibility, next_optional_theme_id, next_theme_id, sync_custom_buttons_into_monitor,
    wrap_hour, HitBtn,
};
use super::widgets_helpers::{pick_open_path, pick_save_path};
use super::{SettingsEvent, SettingsTab, SettingsWindow};

impl SettingsWindow {
    pub(super) fn apply_btn(
        &mut self,
        btn: HitBtn,
        cfg: &mut MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> SettingsEvent {
        match btn {
            HitBtn::Close => {
                self.close();
                SettingsEvent::None
            }
            HitBtn::Tab(t) => {
                self.switch_tab(t);
                SettingsEvent::None
            }
            HitBtn::FocusSearch => {
                self.search_focused = true;
                self.editing_battery_device_id = None;
                self.editing_profile_name = false;
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ClearSearch => {
                self.search_query.clear();
                self.search_selected = 0;
                self.search_focused = true;
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::SelectSearchResult { tab, title } => {
                self.switch_tab(tab);
                self.search_focused = false;
                self.search_query.clear();
                self.search_selected = 0;
                self.status_banner = format!("Opened: {title} ({})", tab.display_name());
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ResetCurrentTab => {
                match self.tab {
                    SettingsTab::Modules => {
                        let def = MiniGlassConfig::default();
                        cfg.language = def.language;
                        cfg.taskbar = def.taskbar;
                        cfg.dock.enabled = def.dock.enabled;
                        cfg.launcher.enabled = def.launcher.enabled;
                        cfg.widgets.enabled = def.widgets.enabled;
                        cfg.wallpaper.enabled = def.wallpaper.enabled;
                        cfg.screensaver.enabled = def.screensaver.enabled;
                        cfg.battery.enabled = def.battery.enabled;
                        cfg.enable_audio_visualizer = def.enable_audio_visualizer;
                        cfg.tiling = def.tiling;
                        cfg.focus = def.focus;
                        cfg.context_menu.desktop_enabled = def.context_menu.desktop_enabled;
                        cfg.automation.battery_saver_enabled = def.automation.battery_saver_enabled;
                        cfg.automation.battery_reduce_blur = def.automation.battery_reduce_blur;
                        cfg.automation.battery_pause_wallpaper_rotation =
                            def.automation.battery_pause_wallpaper_rotation;
                        cfg.automation.battery_target_theme = def.automation.battery_target_theme;
                        cfg.active_profile = None;
                    }
                    SettingsTab::Themes => {
                        let def = MiniGlassConfig::default();
                        cfg.theme = def.theme;
                        cfg.active_custom_theme = None;
                        cfg.accent_mode = def.accent_mode;
                        cfg.manual_accent_hex = def.manual_accent_hex;
                        cfg.glass = def.glass;
                        cfg.blur_strength = def.blur_strength;
                        cfg.live_refraction_enabled = def.live_refraction_enabled;
                        cfg.automation.theme_schedule_mode = def.automation.theme_schedule_mode;
                        cfg.automation.day_theme = def.automation.day_theme;
                        cfg.automation.night_theme = def.automation.night_theme;
                        cfg.automation.day_start_hour = def.automation.day_start_hour;
                        cfg.automation.night_start_hour = def.automation.night_start_hour;
                    }
                    SettingsTab::Dock => {
                        cfg.dock = DockConfig::default();
                        self.highlighted_pinned_idx = None;
                        self.highlighted_dock_widget_id = None;
                    }
                    SettingsTab::Launcher => {
                        cfg.launcher = LauncherConfig::default();
                    }
                    SettingsTab::Widgets => {
                        cfg.widgets = WidgetsConfig::default();
                        self.highlighted_desktop_widget_id = None;
                    }
                    SettingsTab::ContextMenu => {
                        cfg.context_menu = ContextMenuConfig::default();
                    }
                    SettingsTab::Battery => {
                        cfg.battery = BatteryConfig::default();
                        self.editing_battery_device_id = None;
                        self.editing_battery_name_buf.clear();
                    }
                    SettingsTab::WallpaperOled => {
                        cfg.wallpaper = WallpaperConfig::default();
                        cfg.screensaver = ScreensaverConfig::default();
                    }
                    SettingsTab::Updates => {
                        cfg.updater = UpdaterConfig::default();
                    }
                }
                self.status_banner = format!("Reset {} to defaults", self.tab.display_name());
                self.dirty = true;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetLanguage(lang) => {
                cfg.language = lang;
                self.status_banner = format!("Language set to {}", lang.display_name());
                SettingsEvent::ConfigChanged
            }
            HitBtn::LoadProfile(slug) => match load_profile(&slug) {
                Ok(mut loaded) => {
                    sanitize_imported_config(&mut loaded, cfg);
                    loaded.active_profile = Some(slug.clone());
                    *cfg = loaded;
                    self.status_banner =
                        format!("Loaded profile '{}'", format_profile_display_name(&slug));
                    self.dirty = true;
                    SettingsEvent::ConfigChanged
                }
                Err(err) => {
                    self.status_banner = format!("Failed to load profile: {err}");
                    SettingsEvent::None
                }
            },
            HitBtn::DeleteProfile(slug) => {
                if is_builtin_profile(&slug) {
                    return SettingsEvent::None;
                }
                match delete_profile(&slug) {
                    Ok(()) => {
                        let cleared = cfg.active_profile.as_deref() == Some(slug.as_str());
                        if cleared {
                            cfg.active_profile = None;
                        }
                        self.profiles = list_profiles();
                        self.status_banner =
                            format!("Deleted profile '{}'", format_profile_display_name(&slug));
                        self.dirty = true;
                        if cleared {
                            SettingsEvent::ConfigChanged
                        } else {
                            SettingsEvent::None
                        }
                    }
                    Err(err) => {
                        self.status_banner = format!("Failed to delete profile: {err}");
                        SettingsEvent::None
                    }
                }
            }
            HitBtn::StartEditProfileName => {
                self.editing_profile_name = true;
                self.editing_battery_device_id = None;
                self.search_focused = false;
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::SaveCurrentProfile => self.commit_save_profile(cfg),
            HitBtn::ExportConfigToml => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                if let Some(path) = pick_save_path(hwnd, "Export MiniGlass Configuration", &[("MiniGlass Config (*.toml)", "*.toml")], Some("toml"), Some("miniglass-config.toml")) {
                    match export_config_to(&path, cfg) {
                        Ok(()) => {
                            self.status_banner = format!("Exported config to {}", path.display());
                        }
                        Err(err) => {
                            self.status_banner = format!("Config export failed: {err}");
                        }
                    }
                }
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ImportConfigToml => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                if let Some(path) = pick_open_path(hwnd, "Import MiniGlass Configuration", &[("MiniGlass Config (*.toml)", "*.toml")], Some("toml"), false) {
                    match import_config_from(&path) {
                        Ok(mut imported) => {
                            sanitize_imported_config(&mut imported, cfg);
                            *cfg = imported;
                            self.refresh_profiles_and_themes();
                            self.status_banner =
                                format!("Imported config from {}", path.display());
                            self.dirty = true;
                            return SettingsEvent::ConfigChanged;
                        }
                        Err(err) => {
                            self.status_banner = format!("Invalid config file: {err}");
                            self.dirty = true;
                        }
                    }
                }
                SettingsEvent::None
            }
            HitBtn::ToggleAutoBatterySaver => {
                cfg.automation.battery_saver_enabled = !cfg.automation.battery_saver_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleAutoBatteryReduceBlur => {
                cfg.automation.battery_reduce_blur = !cfg.automation.battery_reduce_blur;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleAutoBatteryPauseWallpaper => {
                cfg.automation.battery_pause_wallpaper_rotation =
                    !cfg.automation.battery_pause_wallpaper_rotation;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleAutoBatteryTheme => {
                cfg.automation.battery_target_theme =
                    next_optional_theme_id(cfg.automation.battery_target_theme);
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleTaskbarHide => {
                cfg.taskbar.hide_native = !cfg.taskbar.hide_native;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDock => {
                cfg.dock.enabled = !cfg.dock.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncher => {
                cfg.launcher.enabled = !cfg.launcher.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWidgets => {
                cfg.widgets.enabled = !cfg.widgets.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWallpaper => {
                cfg.wallpaper.enabled = !cfg.wallpaper.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleScreensaver => {
                cfg.screensaver.enabled = !cfg.screensaver.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryModule => {
                cfg.battery.enabled = !cfg.battery.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleAudioVisualizer => {
                cfg.enable_audio_visualizer = !cfg.enable_audio_visualizer;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleTilingEnabled => {
                cfg.tiling.enabled = !cfg.tiling.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetTilingLayout(layout) => {
                cfg.tiling.default_layout = layout;
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustTilingGap(delta) => {
                cfg.tiling.gap_px = (cfg.tiling.gap_px + delta).clamp(0, 32);
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleTilingShiftDrag => {
                cfg.tiling.hold_shift_to_tile = !cfg.tiling.hold_shift_to_tile;
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustFocusWorkMin(delta) => {
                cfg.focus.work_minutes = (cfg.focus.work_minutes as i32 + delta).clamp(5, 90) as u32;
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustFocusShortBreakMin(delta) => {
                cfg.focus.short_break_minutes =
                    (cfg.focus.short_break_minutes as i32 + delta).clamp(1, 30) as u32;
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustFocusLongBreakMin(delta) => {
                cfg.focus.long_break_minutes =
                    (cfg.focus.long_break_minutes as i32 + delta).clamp(5, 60) as u32;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleFocusDimWidgets => {
                cfg.focus.dim_secondary_widgets = !cfg.focus.dim_secondary_widgets;
                SettingsEvent::ConfigChanged
            }
            HitBtn::OpenOnboardingWizard => {
                cfg.onboarding_completed = false;
                self.open_onboarding_requested = true;
                self.status_banner = tr(cfg.language, "onboarding.title").to_string();
                self.dirty = true;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDesktopContextMenu => {
                cfg.context_menu.desktop_enabled = !cfg.context_menu.desktop_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleContextMenuScope => {
                cfg.context_menu.scope = cfg.context_menu.scope.next();
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuOpen => {
                cfg.context_menu.show_open_section = !cfg.context_menu.show_open_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuClipboard => {
                cfg.context_menu.show_clipboard_section = !cfg.context_menu.show_clipboard_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuArchive => {
                cfg.context_menu.show_archive_section = !cfg.context_menu.show_archive_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuManage => {
                cfg.context_menu.show_manage_section = !cfg.context_menu.show_manage_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuWindow => {
                cfg.context_menu.show_window_section = !cfg.context_menu.show_window_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuTools => {
                cfg.context_menu.show_tools_section = !cfg.context_menu.show_tools_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuMiniGlass => {
                cfg.context_menu.show_miniglass_section = !cfg.context_menu.show_miniglass_section;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleContextMenuClassicFallback => {
                cfg.context_menu.show_classic_fallback = !cfg.context_menu.show_classic_fallback;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleAutostart => {
                let next = !self.autostart_enabled;
                self.autostart_enabled = next;
                self.autostart_shared.store(next, Ordering::Relaxed);
                let shared = self.autostart_shared.clone();
                if let Ok(exe) = std::env::current_exe() {
                    let exe_s = exe.to_string_lossy().into_owned();
                    std::thread::spawn(move || {
                        if set_autostart(next, &exe_s).is_err() {
                            shared.store(!next, Ordering::Relaxed);
                        }
                    });
                }
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ToggleUpdater => {
                cfg.updater.enabled = !cfg.updater.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::RestoreTaskbarNow => SettingsEvent::RestoreTaskbarNow,
            HitBtn::RestoreAllDefaults => SettingsEvent::RestoreAllDefaults,
            HitBtn::QuitApp => SettingsEvent::QuitApp,
            HitBtn::SetTheme(t) => {
                let prev_theme = cfg.theme;
                let was_using_preset = cfg.glass == GlassOpacityConfig::default()
                    || glass_presets_for_theme(prev_theme)
                        .iter()
                        .any(|p| p.matches(&cfg.glass));
                cfg.theme = t;
                cfg.active_custom_theme = None;
                if was_using_preset {
                    cfg.glass = recommended_glass_preset(t).to_glass_config();
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::SelectCustomTheme(id) => {
                cfg.active_custom_theme = Some(id.clone());
                self.status_banner = format!("Activated custom theme '{id}'");
                SettingsEvent::ConfigChanged
            }
            HitBtn::OpenThemesFolder => {
                let dir = user_themes_dir();
                let _ = std::fs::create_dir_all(&dir);
                match std::process::Command::new("explorer.exe").arg(&dir).spawn() {
                    Ok(_) => {
                        self.status_banner = format!("Opened {}", dir.display());
                    }
                    Err(err) => {
                        self.status_banner = format!("Could not open themes folder: {err}");
                    }
                }
                SettingsEvent::None
            }
            HitBtn::SaveCurrentThemeJson => {
                let mut tokens = resolve_theme_tokens(cfg);
                if cfg.active_custom_theme.is_none() {
                    let base_slug = profile_slug(&tokens.id);
                    tokens.id = format!("{base_slug}_custom");
                    tokens.name = format!("{} Custom", tokens.name);
                }
                match save_user_theme_json(&tokens) {
                    Ok(path) => {
                        self.user_themes = list_user_themes();
                        self.status_banner = format!("Saved theme JSON: {}", path.display());
                    }
                    Err(err) => {
                        self.status_banner = format!("Failed to save theme JSON: {err}");
                    }
                }
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::RefreshUserThemes => {
                self.user_themes = list_user_themes();
                self.status_banner = format!("Found {} custom theme(s)", self.user_themes.len());
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ToggleLiveRefraction => {
                cfg.live_refraction_enabled = !cfg.live_refraction_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ThemeEditorLoadActive => {
                let active = resolve_theme_tokens(cfg);
                self.theme_editor.sync_from_tokens(&active);
                self.status_banner = format!(
                    "{}: {}",
                    tr(cfg.language, "theme_editor.loaded"),
                    active.name
                );
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ThemeEditorStartEditName => {
                self.theme_editor.editing_name = true;
                self.editing_profile_name = false;
                self.editing_battery_device_id = None;
                self.search_focused = false;
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ThemeEditorToggleDark => {
                self.theme_editor.toggle_dark();
                self.dirty = true;
                SettingsEvent::None
            }
            HitBtn::ThemeEditorSaveJson => {
                self.theme_editor.editing_name = false;
                let tok = self.theme_editor.to_saveable_tokens();
                match save_user_theme_json(&tok) {
                    Ok(path) => {
                        self.user_themes = list_user_themes();
                        cfg.active_custom_theme = Some(tok.id.clone());
                        self.status_banner = format!(
                            "{}: {}",
                            tr(cfg.language, "theme_editor.saved"),
                            path.display()
                        );
                        self.dirty = true;
                        SettingsEvent::ConfigChanged
                    }
                    Err(err) => {
                        self.status_banner = format!(
                            "{}: {err}",
                            tr(cfg.language, "theme_editor.save_failed")
                        );
                        self.dirty = true;
                        SettingsEvent::None
                    }
                }
            }
            HitBtn::ThemeEditorSlider { .. } => SettingsEvent::None,
            HitBtn::SetThemeScheduleMode(mode) => {
                cfg.automation.theme_schedule_mode = mode;
                self.status_banner = format!("Theme schedule: {}", mode.display_name());
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleScheduleDayTheme => {
                cfg.automation.day_theme = next_theme_id(cfg.automation.day_theme);
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleScheduleNightTheme => {
                cfg.automation.night_theme = next_theme_id(cfg.automation.night_theme);
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustScheduleDayHour(delta) => {
                cfg.automation.day_start_hour = wrap_hour(cfg.automation.day_start_hour, delta);
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustScheduleNightHour(delta) => {
                cfg.automation.night_start_hour =
                    wrap_hour(cfg.automation.night_start_hour, delta);
                SettingsEvent::ConfigChanged
            }
            HitBtn::ApplyThemeGlassPreset(idx) => {
                if let Some(preset) = glass_presets_for_theme(cfg.theme).get(idx) {
                    cfg.glass = preset.to_glass_config();
                    self.status_banner = format!(
                        "Applied '{}' glass preset for {}",
                        preset.name,
                        cfg.theme.display_name()
                    );
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::SetAccentMode(m) => {
                cfg.accent_mode = m;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetManualAccent(hex) => {
                cfg.accent_mode = AccentMode::Manual;
                cfg.manual_accent_hex = hex;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleGlassSyncAll => {
                cfg.glass.sync_all = !cfg.glass.sync_all;
                SettingsEvent::ConfigChanged
            }
            HitBtn::GlassSlider { .. } => SettingsEvent::ConfigChanged,
            HitBtn::SelectAllMonitors => {
                self.selected_monitor = None;
                SettingsEvent::None
            }
            HitBtn::SelectMonitor(idx) => {
                self.selected_monitor = Some(idx);
                SettingsEvent::None
            }
            HitBtn::CycleDockPos => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.position = next_dock_position(entry.position);
                    }
                } else {
                    let cur = consensus_position(cfg, monitors).unwrap_or(cfg.dock.default_monitor.position);
                    let next = next_dock_position(cur);
                    cfg.dock.default_monitor.position = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.position = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleDockVisibility => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.visibility = next_dock_visibility(entry.visibility);
                    }
                } else {
                    let cur = consensus_visibility(cfg, monitors)
                        .unwrap_or(cfg.dock.default_monitor.visibility);
                    let next = next_dock_visibility(cur);
                    cfg.dock.default_monitor.visibility = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.visibility = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockAutoHideDesktop => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.auto_hide_show_on_desktop = !entry.auto_hide_show_on_desktop;
                    }
                } else {
                    let all_on = if monitors.is_empty() {
                        cfg.dock.default_monitor.auto_hide_show_on_desktop
                    } else {
                        monitors
                            .iter()
                            .all(|m| cfg.dock.config_for_monitor(&m.id).auto_hide_show_on_desktop)
                    };
                    let next = !all_on;
                    cfg.dock.default_monitor.auto_hide_show_on_desktop = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.auto_hide_show_on_desktop = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockAdaptiveCompactBar => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.adaptive_compact_bar = !entry.adaptive_compact_bar;
                    }
                } else {
                    let all_on = if monitors.is_empty() {
                        cfg.dock.default_monitor.adaptive_compact_bar
                    } else {
                        monitors
                            .iter()
                            .all(|m| cfg.dock.config_for_monitor(&m.id).adaptive_compact_bar)
                    };
                    let next = !all_on;
                    cfg.dock.default_monitor.adaptive_compact_bar = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.adaptive_compact_bar = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleMonitorDock => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.enabled = !entry.enabled;
                    }
                } else {
                    let all_on = !monitors.is_empty()
                        && monitors
                            .iter()
                            .all(|m| cfg.dock.config_for_monitor(&m.id).enabled);
                    let next = if monitors.is_empty() {
                        !cfg.dock.default_monitor.enabled
                    } else {
                        !all_on
                    };
                    cfg.dock.default_monitor.enabled = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.enabled = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockClock24h => {
                cfg.dock.clock_24h = !cfg.dock.clock_24h;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockClockSeconds => {
                cfg.dock.clock_show_seconds = !cfg.dock.clock_show_seconds;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockLyrics => {
                cfg.dock.show_lyrics_in_dock = !cfg.dock.show_lyrics_in_dock;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWeatherFahrenheit => {
                cfg.dock.weather_fahrenheit = !cfg.dock.weather_fahrenheit;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockWindowPreviews => {
                cfg.dock.show_window_previews = !cfg.dock.show_window_previews;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockDragDrop => {
                cfg.dock.enable_drag_drop = !cfg.dock.enable_drag_drop;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockAttentionBadges => {
                cfg.dock.show_attention_badges = !cfg.dock.show_attention_badges;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockProgressIndicators => {
                cfg.dock.show_progress_indicators = !cfg.dock.show_progress_indicators;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ImportPinnedApps => {
                let imported = import_windows_pinned_taskbar_apps();
                if imported.is_empty() {
                    self.status_banner = "No Windows taskbar shortcuts found to import".into();
                    SettingsEvent::None
                } else {
                    let count = imported.len();
                    cfg.dock.pinned_apps = imported;
                    self.highlighted_pinned_idx = None;
                    self.status_banner = format!("Imported {count} pinned Windows apps");
                    SettingsEvent::ConfigChanged
                }
            }
            HitBtn::MovePinnedApp { index, delta } => {
                if cfg.dock.move_pinned_app_by(index, delta) {
                    let next_idx = (index as isize + delta)
                        .clamp(0, cfg.dock.pinned_apps.len().saturating_sub(1) as isize)
                        as usize;
                    self.highlighted_pinned_idx = Some(next_idx);
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::RemovePinnedApp { index } => {
                if cfg.dock.unpin_app_at(index).is_some() {
                    self.highlighted_pinned_idx = None;
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::ToggleDockWidget { widget_id, kind } => {
                let target_vis = {
                    let mcfg = active_dock_monitor_cfg(cfg, monitors, self.selected_monitor);
                    let eff = mcfg.effective_widgets(&cfg.dock.custom_buttons);
                    !eff.iter()
                        .find(|w| w.id == widget_id)
                        .map(|w| w.visible)
                        .unwrap_or_else(|| {
                            if matches!(
                                kind,
                                DockWidgetKind::Notifications
                                    | DockWidgetKind::FolderStack
                                    | DockWidgetKind::VirtualDesktops
                                    | DockWidgetKind::FocusMode
                            ) {
                                false
                            } else {
                                mcfg.legacy_flag_visible(kind)
                            }
                        })
                };
                if kind == DockWidgetKind::CustomButton {
                    if let Some(btn) = cfg.dock.custom_buttons.iter_mut().find(|b| b.id == widget_id)
                    {
                        btn.visible = target_vis;
                    }
                }
                mutate_dock_monitor_cfg(cfg, monitors, self.selected_monitor, |mcfg, custom| {
                    sync_custom_buttons_into_monitor(mcfg, custom);
                    mcfg.set_widget_visible(&widget_id, kind, target_vis);
                });
                self.highlighted_dock_widget_id = Some(widget_id);
                SettingsEvent::ConfigChanged
            }
            HitBtn::MoveDockWidget { widget_id, delta } => {
                let mut changed = false;
                mutate_dock_monitor_cfg(cfg, monitors, self.selected_monitor, |mcfg, custom| {
                    sync_custom_buttons_into_monitor(mcfg, custom);
                    changed |= mcfg.move_widget(&widget_id, delta);
                });
                self.highlighted_dock_widget_id = Some(widget_id);
                if changed {
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::CycleDockWidgetZone { widget_id } => {
                let next_zone = {
                    let mcfg = active_dock_monitor_cfg(cfg, monitors, self.selected_monitor);
                    let cur = mcfg
                        .effective_widgets(&cfg.dock.custom_buttons)
                        .into_iter()
                        .find(|w| w.id == widget_id)
                        .map(|w| w.zone)
                        .unwrap_or(DockZone::Right);
                    match cur {
                        DockZone::Left => DockZone::Center,
                        DockZone::Center => DockZone::Right,
                        DockZone::Right => DockZone::Left,
                    }
                };
                if let Some(btn) = cfg.dock.custom_buttons.iter_mut().find(|b| b.id == widget_id) {
                    btn.zone = next_zone;
                }
                mutate_dock_monitor_cfg(cfg, monitors, self.selected_monitor, |mcfg, custom| {
                    sync_custom_buttons_into_monitor(mcfg, custom);
                    mcfg.set_widget_zone(&widget_id, next_zone);
                });
                self.highlighted_dock_widget_id = Some(widget_id);
                SettingsEvent::ConfigChanged
            }
            HitBtn::RemoveCustomDockButton { id } => {
                cfg.dock.custom_buttons.retain(|b| b.id != id);
                cfg.dock.default_monitor.widgets.retain(|w| w.id != id);
                for mcfg in cfg.dock.per_monitor.values_mut() {
                    mcfg.widgets.retain(|w| w.id != id);
                }
                if self.highlighted_dock_widget_id.as_deref() == Some(&id) {
                    self.highlighted_dock_widget_id = None;
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::AddCustomDockButton => {
                let presets = [
                    ("Files", "explorer.exe"),
                    ("Terminal", "wt.exe"),
                    ("Notepad", "notepad.exe"),
                    ("Search Web", "https://duckduckgo.com"),
                ];
                let idx = cfg.dock.custom_buttons.len();
                let (lbl, cmd) = if idx < presets.len() {
                    presets[idx]
                } else {
                    ("Shortcut", "explorer.exe")
                };
                let target_mon_id = self
                    .selected_monitor
                    .and_then(|i| monitors.get(i))
                    .map(|m| m.id.clone())
                    .unwrap_or_default();
                let new_id = cfg.dock.add_custom_button(
                    &target_mon_id,
                    CustomDockButton {
                        id: String::new(),
                        label: lbl.to_string(),
                        icon_path: String::new(),
                        command: cmd.to_string(),
                        args: String::new(),
                        zone: DockZone::Right,
                        visible: true,
                    },
                );
                if self.selected_monitor.is_none() {
                    for mcfg in cfg.dock.per_monitor.values_mut() {
                        sync_custom_buttons_into_monitor(mcfg, &cfg.dock.custom_buttons);
                    }
                }
                self.highlighted_dock_widget_id = Some(new_id);
                self.status_banner = format!("Added custom dock button: {lbl}");
                SettingsEvent::ConfigChanged
            }
            HitBtn::AddDockStack => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                let Some(dir) = pick_open_path(hwnd, "Select Folder for Dock Stack", &[], None, true).map(|p| p.to_string_lossy().into_owned()) else {
                    return SettingsEvent::None;
                };
                let idx = cfg.dock.stacks.len() + 1;
                let name = std::path::Path::new(&dir)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Folder")
                    .to_string();
                cfg.dock.stacks.push(DockStackConfig {
                    id: format!("stack-{idx}"),
                    name: name.clone(),
                    folder_path: dir,
                    max_items: 12,
                });
                self.status_banner = format!("{}: {name}", tr(cfg.language, "stacks.add"));
                SettingsEvent::ConfigChanged
            }
            HitBtn::PickDockStackFolder(idx) => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                if let Some(dir) = pick_open_path(hwnd, "Select Folder for Dock Stack", &[], None, true).map(|p| p.to_string_lossy().into_owned()) {
                    if let Some(stack) = cfg.dock.stacks.get_mut(idx) {
                        if let Some(folder_name) = std::path::Path::new(&dir)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .filter(|s| !s.is_empty())
                        {
                            stack.name = folder_name.to_string();
                        }
                        stack.folder_path = dir;
                    }
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::RemoveDockStack(idx) => {
                if idx < cfg.dock.stacks.len() {
                    cfg.dock.stacks.remove(idx);
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::CycleHotkeyMode => {
                cfg.launcher.hotkey_mode = match cfg.launcher.hotkey_mode {
                    LauncherHotkeyMode::WinKeySolo => LauncherHotkeyMode::Both,
                    LauncherHotkeyMode::Both => LauncherHotkeyMode::AltSpace,
                    LauncherHotkeyMode::AltSpace => LauncherHotkeyMode::WinKeySolo,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleCursorMonitor => {
                cfg.launcher.open_on_cursor_monitor = !cfg.launcher.open_on_cursor_monitor;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleLaunchpadColumns => {
                cfg.launcher.columns = match cfg.launcher.columns {
                    4 => 5,
                    5 => 6,
                    6 => 7,
                    7 => 8,
                    _ => 4,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherFrecency => {
                cfg.launcher.enable_frecency = !cfg.launcher.enable_frecency;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherOpenWindows => {
                cfg.launcher.enable_open_windows_search = !cfg.launcher.enable_open_windows_search;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherFileSearch => {
                cfg.launcher.enable_file_search = !cfg.launcher.enable_file_search;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherClipboardHistory => {
                cfg.launcher.enable_clipboard_history = !cfg.launcher.enable_clipboard_history;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherPersistClipboard => {
                cfg.launcher.persist_clipboard_history = !cfg.launcher.persist_clipboard_history;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherUnitConverter => {
                cfg.launcher.enable_unit_converter = !cfg.launcher.enable_unit_converter;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncherCurrencyConverter => {
                cfg.launcher.enable_currency_converter = !cfg.launcher.enable_currency_converter;
                SettingsEvent::ConfigChanged
            }
            HitBtn::OpenLaunchpadEdit => SettingsEvent::OpenLaunchpadEdit,
            HitBtn::ToggleWidgetEdit => {
                cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWidgetSnap => {
                cfg.widgets.snap_enabled = !cfg.widgets.snap_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleGridSize => {
                cfg.widgets.grid_size = match cfg.widgets.grid_size {
                    8 => 16,
                    16 => 24,
                    24 => 32,
                    _ => 8,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::AddWidget(kind) => {
                let (w, h) = kind.default_size();
                let id = next_unique_widget_id(&cfg.widgets.instances);
                let mon = self
                    .selected_monitor
                    .and_then(|i| monitors.get(i))
                    .or_else(|| monitors.first());
                let (mon_id, cx, cy) = if let Some(m) = mon {
                    let (x, y) = centered_widget_origin_dip(m, w, h, cfg.widgets.instances.len());
                    (m.id.clone(), x, y)
                } else {
                    (String::new(), 120, 120)
                };
                cfg.widgets.instances.push(WidgetInstanceConfig {
                    id: id.clone(),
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
                cfg.widgets.enabled = true;
                self.highlighted_desktop_widget_id = Some(id);
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDesktopWidgetVisible { id } => {
                if let Some(inst) = cfg.widgets.instances.iter_mut().find(|i| i.id == id) {
                    inst.visible = !inst.visible;
                    self.highlighted_desktop_widget_id = Some(id);
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::RemoveDesktopWidget { id } => {
                let prev = cfg.widgets.instances.len();
                cfg.widgets.instances.retain(|i| i.id != id);
                if cfg.widgets.instances.len() != prev {
                    if self.highlighted_desktop_widget_id.as_deref() == Some(&id) {
                        self.highlighted_desktop_widget_id = None;
                    }
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::SetWallpaperPackMode(mode) => {
                cfg.wallpaper.pack_mode = mode;
                cfg.wallpaper.enabled = true;
                SettingsEvent::ConfigChanged
            }
            HitBtn::PickWallpaperFolder => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                let Some(folder) = pick_open_path(hwnd, "Select Wallpaper Folder for MiniGlass", &[], None, true).map(|p| p.to_string_lossy().into_owned()) else {
                    return SettingsEvent::None;
                };
                cfg.wallpaper.folder_path = folder;
                cfg.wallpaper.pack_mode = WallpaperPackMode::CustomFolder;
                cfg.wallpaper.enabled = true;
                SettingsEvent::ConfigChanged
            }
            HitBtn::PrevWallpaper => SettingsEvent::PrevWallpaper,
            HitBtn::NextWallpaper => SettingsEvent::NextWallpaper,
            HitBtn::SelectWallpaper(idx) => SettingsEvent::SelectWallpaper(idx),
            HitBtn::ToggleWallpaperRotationPaused => {
                cfg.wallpaper.rotation_paused = !cfg.wallpaper.rotation_paused;
                if cfg.wallpaper.rotation_paused {
                    cfg.wallpaper.pinned_wallpaper = self
                        .current_wallpaper_path
                        .as_deref()
                        .map(WallpaperConfig::wallpaper_key);
                    self.status_banner = tr(cfg.language, "wallpaper.pause_rotation").to_string();
                } else {
                    cfg.wallpaper.pinned_wallpaper = None;
                    self.status_banner = "Wallpaper rotation resumed".to_string();
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWallpaperVeto(path) => {
                let vetoed = cfg.wallpaper.toggle_wallpaper_excluded(&path);
                let name = format_wallpaper_label(&path);
                self.status_banner = if vetoed {
                    format!("Excluded '{name}' from wallpaper rotation")
                } else {
                    format!("Included '{name}' in wallpaper rotation")
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetWallpaperTransition(t) => {
                cfg.wallpaper.transition = t;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetWallpaperInterval(secs) => {
                cfg.wallpaper.rotate_interval_seconds = secs;
                cfg.wallpaper.rotate_interval_minutes = (secs / 60).max(1);
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetWallpaperTransitionDuration(ms) => {
                cfg.wallpaper.transition_duration_ms = ms;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWallpaperOnlineSync => {
                cfg.wallpaper.online_sync_enabled = !cfg.wallpaper.online_sync_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SyncOnlineWallpaperPack => SettingsEvent::SyncOnlineWallpaperPack,
            HitBtn::SetWallpaperLiveShader(kind) => {
                cfg.wallpaper.live_shader = kind;
                cfg.wallpaper.enabled = true;
                SettingsEvent::ConfigChanged
            }
            HitBtn::PickWallpaperVideo => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                if let Some(path) = pick_open_path(hwnd, "Select Video Wallpaper", &[("Video Files (*.mp4, *.webm)", "*.mp4;*.webm")], None, false) {
                    cfg.wallpaper.video_path = Some(path.to_string_lossy().into_owned());
                    cfg.wallpaper.enabled = true;
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::ClearWallpaperVideo => {
                cfg.wallpaper.video_path = None;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetScreensaverStyle(style) => {
                cfg.screensaver.style = style;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleScreensaverShowDate => {
                cfg.screensaver.show_date = !cfg.screensaver.show_date;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleScreensaverSecondsArc => {
                cfg.screensaver.show_seconds_arc = !cfg.screensaver.show_seconds_arc;
                SettingsEvent::ConfigChanged
            }
            HitBtn::PreviewScreensaver => SettingsEvent::PreviewScreensaver,
            HitBtn::TogglePixelShift => {
                cfg.screensaver.oled_pixel_shift = !cfg.screensaver.oled_pixel_shift;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleSaverTimeout => {
                cfg.screensaver.idle_timeout_seconds = match cfg.screensaver.idle_timeout_seconds {
                    60 => 180,
                    180 => 300,
                    300 => 600,
                    600 => 900,
                    _ => 60,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleSaverBrightness => {
                let b = cfg.screensaver.max_brightness;
                cfg.screensaver.max_brightness = if b < 0.45 {
                    0.55
                } else if b < 0.65 {
                    0.72
                } else if b < 0.80 {
                    0.85
                } else if b < 0.95 {
                    1.0
                } else {
                    0.35
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDeferFullscreen => {
                cfg.updater.defer_in_fullscreen = !cfg.updater.defer_in_fullscreen;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CheckUpdatesNow => SettingsEvent::CheckUpdatesNow,
            HitBtn::ExportDiagnosticsZip => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                let picked = pick_save_path(
                    hwnd,
                    "Export MiniGlass Diagnostics",
                    &[("MiniGlass Diagnostics (*.zip)", "*.zip")],
                    Some("zip"),
                    Some("miniglass-diagnostics.zip"),
                );
                self.dirty = true;
                match picked {
                    Some(path) => SettingsEvent::ExportDiagnosticsZip(path),
                    None => SettingsEvent::None,
                }
            }
            HitBtn::ToggleBatteryHideWhenEmpty => {
                cfg.battery.hide_when_empty = !cfg.battery.hide_when_empty;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryShowPct => {
                cfg.battery.show_percentage_text = !cfg.battery.show_percentage_text;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryAutoCompact => {
                cfg.battery.auto_compact_when_crowded = !cfg.battery.auto_compact_when_crowded;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleBatteryPollInterval => {
                cfg.battery.poll_interval_secs = match cfg.battery.poll_interval_secs {
                    2 => 4,
                    4 => 8,
                    8 => 15,
                    15 => 30,
                    _ => 2,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::RefreshBatteryNow => SettingsEvent::RefreshBattery,
            HitBtn::ExportBatteryDiagnostics => SettingsEvent::ExportBatteryDiagnostics,
            HitBtn::AdjustBatteryLowThreshold(delta) => {
                let next = (cfg.battery.low_battery_threshold as i16 + delta as i16).clamp(5, 50) as u8;
                cfg.battery.low_battery_threshold = next;
                if cfg.battery.critical_battery_threshold > next {
                    cfg.battery.critical_battery_threshold = next;
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::AdjustBatteryCriticalThreshold(delta) => {
                let max_crit = cfg.battery.low_battery_threshold.min(30) as i16;
                let next = (cfg.battery.critical_battery_threshold as i16 + delta as i16)
                    .clamp(3, max_crit.max(3)) as u8;
                cfg.battery.critical_battery_threshold = next;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryVisualAlert => {
                cfg.battery.visual_alert_enabled = !cfg.battery.visual_alert_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryAudioAlert => {
                cfg.battery.audio_alert_enabled = !cfg.battery.audio_alert_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryFullChargeAlert => {
                cfg.battery.full_charge_alert_enabled = !cfg.battery.full_charge_alert_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryDeferFullscreen => {
                cfg.battery.defer_alerts_in_fullscreen = !cfg.battery.defer_alerts_in_fullscreen;
                SettingsEvent::ConfigChanged
            }
            HitBtn::StartEditBatteryName {
                device_id,
                current_name,
            } => {
                if self.editing_battery_device_id.as_deref() == Some(device_id.as_str()) {
                    self.commit_battery_name_edit(cfg)
                } else {
                    self.editing_battery_device_id = Some(device_id);
                    self.editing_battery_name_buf = current_name;
                    SettingsEvent::None
                }
            }
            HitBtn::ClearBatteryCustomName { device_id } => {
                if self.editing_battery_device_id.as_deref() == Some(device_id.as_str()) {
                    self.editing_battery_device_id = None;
                    self.editing_battery_name_buf.clear();
                }
                if let Some(entry) = cfg.battery.device_configs.get_mut(&device_id) {
                    entry.custom_name = None;
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::MoveBatteryDevice { device_id, delta } => {
                let mut ids: Vec<String> = cfg
                    .battery
                    .device_order
                    .iter()
                    .cloned()
                    .chain(
                        cfg.battery
                            .device_configs
                            .keys()
                            .filter(|id| !cfg.battery.device_order.contains(*id))
                            .cloned(),
                    )
                    .collect();
                if !ids.iter().any(|id| id == &device_id) {
                    ids.push(device_id.clone());
                }
                if cfg.battery.move_device_order(&ids, &device_id, delta) {
                    SettingsEvent::ConfigChanged
                } else {
                    SettingsEvent::None
                }
            }
            HitBtn::ToggleBatteryDeviceHidden { device_id } => {
                let entry = cfg.battery.device_configs.entry(device_id).or_default();
                entry.hidden = !entry.hidden;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleBatteryDeviceMute { device_id } => {
                let entry = cfg.battery.device_configs.entry(device_id).or_default();
                entry.mute_alerts = !entry.mute_alerts;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleBatteryDeviceLow { device_id } => {
                let entry = cfg.battery.device_configs.entry(device_id).or_default();
                entry.low_threshold = match entry.low_threshold {
                    None => Some(30),
                    Some(30) => Some(25),
                    Some(25) => Some(20),
                    Some(20) => Some(15),
                    Some(15) => Some(10),
                    Some(_) => None,
                };
                if let (Some(low), Some(crit)) = (entry.low_threshold, entry.critical_threshold) {
                    if crit > low {
                        entry.critical_threshold = Some(low);
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleBatteryDeviceCritical { device_id } => {
                let global_low = cfg.battery.low_battery_threshold;
                let entry = cfg.battery.device_configs.entry(device_id).or_default();
                let low_cap = entry.low_threshold.unwrap_or(global_low);
                entry.critical_threshold = match entry.critical_threshold {
                    None => Some(15.min(low_cap)),
                    Some(15) => Some(10.min(low_cap)),
                    Some(10) => Some(5.min(low_cap)),
                    Some(_) => None,
                };
                SettingsEvent::ConfigChanged
            }
        }
    }

}
