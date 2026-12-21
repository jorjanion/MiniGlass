mod state;
mod tab_battery;
mod tab_context_menu;
mod tab_dock;
mod tab_launcher;
mod tab_modules;
mod tab_themes;
mod tab_updates;
mod tab_wallpaper;
mod tab_widgets;
mod theme_editor;
mod widgets_helpers;

use anyhow::Result;
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, LoadCursorW, SetCursor, SetForegroundWindow, WM_CAPTURECHANGED, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETCURSOR,
};

use miniglass_core::config::{ContextMenuConfig, DockStackConfig, LauncherHotkeyMode, WallpaperPackMode};
use miniglass_core::diagnostics::{export_diagnostics_zip_from_dir, DiagnosticsSnapshot};
use miniglass_core::i18n::{tr, Language};
use miniglass_core::profiles::sanitize_imported_config;
use miniglass_core::{
    autostart::{is_autostart_enabled, set_autostart},
    cursor_monitor, delete_profile, ensure_default_profiles, export_config_to,
    glass_presets_for_theme, import_config_from, import_windows_pinned_taskbar_apps, list_profiles,
    list_user_themes, load_profile, profile_slug, recommended_glass_preset, resolve_theme_tokens,
    save_profile, save_user_theme_json, user_themes_dir, AccentMode, BatteryConfig,
    BatterySnapshot, CustomDockButton, DockConfig, DockMonitorConfig, DockWidgetKind, DockZone,
    GlassOpacityConfig, LauncherConfig, MiniGlassConfig, MonitorInfo, ScreensaverConfig,
    ThemeTokens, UpdaterConfig, WallpaperConfig, WidgetInstanceConfig, WidgetsConfig,
};
use miniglass_render::{
    d2d_color, draw_brand_mark, draw_close_icon, draw_glass_pill, draw_hairline_h,
    draw_hairline_v, draw_text, hairline_color, surface_fill, CompositionSurface, RenderDevice,
    SharedBackdrop, SpringValue, UiTokens, WindowPlacement,
};
use miniglass_widgets::{centered_widget_origin_dip, next_unique_widget_id};

#[allow(unused_imports)]
pub use state::{filter_search_entries, SettingsSearchEntry};

use state::{
    active_dock_monitor_cfg, clamp_settings_size_dip, compute_resized_rect, consensus_position,
    consensus_visibility, cursor_resource_for_code, format_profile_display_name,
    format_wallpaper_label, hit_test_resize_edge, is_builtin_profile, mutate_dock_monitor_cfg,
    next_dock_position, next_dock_visibility, next_optional_theme_id, next_theme_id, pt_in,
    sync_custom_buttons_into_monitor, wrap_hour, GlassSliderKind, HitBtn, HitZone, ResizeEdge,
    ScrollViewport, SettingsViewState, TabDrawCtx, DEFAULT_WIN_H_DIP, DEFAULT_WIN_W_DIP,
    MIN_WIN_H_DIP, MIN_WIN_W_DIP, RESIZE_CORNER_DIP,
};
use theme_editor::{ThemeEditorSlider, ThemeEditorState};
use widgets_helpers::{
    browse_for_folder, draw_compact_btn, draw_search_bar, draw_search_dropdown, draw_tab_icon,
    make_settings_glass_uniform, pick_export_diagnostics_zip_path, pick_export_toml_path,
    pick_import_toml_path, pick_video_file_path, sidebar_version_label,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Modules,
    Themes,
    Dock,
    Launcher,
    Widgets,
    ContextMenu,
    Battery,
    WallpaperOled,
    Updates,
}

impl SettingsTab {
    pub fn all() -> [Self; 9] {
        [
            Self::Modules,
            Self::Themes,
            Self::Dock,
            Self::Launcher,
            Self::Widgets,
            Self::ContextMenu,
            Self::Battery,
            Self::WallpaperOled,
            Self::Updates,
        ]
    }

    pub fn next(self) -> Self {
        let all = Self::all();
        let idx = all.iter().position(|&t| t == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    pub fn prev(self) -> Self {
        let all = Self::all();
        let idx = all.iter().position(|&t| t == self).unwrap_or(0);
        all[(idx + all.len() - 1) % all.len()]
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Modules => "Modules & Safety",
            Self::Themes => "Themes & Glass",
            Self::Dock => "Dock & Monitors",
            Self::Launcher => "Launcher & Win Key",
            Self::Widgets => "Widgets & Snap",
            Self::ContextMenu => "Right-Click Menu",
            Self::Battery => "Peripherals & Battery",
            Self::WallpaperOled => "Wallpaper & OLED",
            Self::Updates => "Updates & About",
        }
    }

    pub fn localized_title(self, lang: Language) -> &'static str {
        match self {
            Self::Modules => tr(lang, "settings.tab.modules"),
            Self::Themes => tr(lang, "themes.title"),
            Self::Dock => tr(lang, "dock.title"),
            Self::Launcher => tr(lang, "launcher.title"),
            Self::Widgets => tr(lang, "widgets.title"),
            Self::ContextMenu => tr(lang, "context_menu.title"),
            Self::Battery => tr(lang, "widgets.battery"),
            Self::WallpaperOled => tr(lang, "wallpaper.title"),
            Self::Updates => tr(lang, "settings.tab.updates"),
        }
    }

    pub fn localized_short_name(self, lang: Language) -> &'static str {
        match self {
            Self::Modules => tr(lang, "settings.tab.modules"),
            Self::Themes => tr(lang, "settings.tab.themes"),
            Self::Dock => tr(lang, "settings.tab.dock"),
            Self::Launcher => tr(lang, "settings.tab.launcher"),
            Self::Widgets => tr(lang, "settings.tab.widgets"),
            Self::ContextMenu => tr(lang, "settings.tab.context_menu"),
            Self::Battery => tr(lang, "settings.tab.battery"),
            Self::WallpaperOled => tr(lang, "settings.tab.wallpaper"),
            Self::Updates => tr(lang, "settings.tab.updates"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    None,
    ConfigChanged,
    RestoreTaskbarNow,
    RestoreAllDefaults,
    CheckUpdatesNow,
    PreviewScreensaver,
    PrevWallpaper,
    NextWallpaper,
    SelectWallpaper(usize),
    SyncOnlineWallpaperPack,
    RefreshBattery,
    ExportBatteryDiagnostics,
    OpenLaunchpadEdit,
    QuitApp,
}

pub struct SettingsWindow {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    is_open: bool,
    is_closing: bool,
    open_spring: SpringValue,
    tab: SettingsTab,
    selected_monitor: Option<usize>,
    hits: Vec<HitZone>,
    dragging: bool,
    drag_start_cursor: [i32; 2],
    drag_start_win: [i32; 2],
    win_pos: [i32; 2],
    win_size_dip: [f32; 2],
    resizing: Option<ResizeEdge>,
    resize_start_cursor: [i32; 2],
    resize_start_rect: [i32; 4],
    resize_cursor_kind: Arc<AtomicU8>,
    scale: f32,
    cursor_dip: Option<[f32; 2]>,
    autostart_enabled: bool,
    autostart_shared: Arc<AtomicBool>,
    autostart_query_started: Arc<AtomicBool>,
    toggle_anim: HashMap<&'static str, f32>,
    scroll_y: f32,
    target_scroll_y: f32,
    max_scroll_y: f32,
    highlighted_pinned_idx: Option<usize>,
    highlighted_dock_widget_id: Option<String>,
    highlighted_desktop_widget_id: Option<String>,
    cached_backdrops: Vec<(MonitorInfo, SharedBackdrop)>,
    active_slider: Option<(GlassSliderKind, f32, f32)>,
    active_theme_slider: Option<(ThemeEditorSlider, f32, f32)>,
    editing_battery_device_id: Option<String>,
    editing_battery_name_buf: String,
    wallpaper_paths: Vec<PathBuf>,
    current_wallpaper_path: Option<PathBuf>,
    search_query: String,
    search_focused: bool,
    search_selected: usize,
    user_themes: Vec<ThemeTokens>,
    theme_editor: ThemeEditorState,
    diagnostics: DiagnosticsSnapshot,
    open_onboarding_requested: bool,
    profiles: Vec<String>,
    editing_profile_name: bool,
    editing_profile_name_buf: String,
    dirty: bool,
    was_animating: bool,
    last_hovered_hit: Option<usize>,
    last_grip_hot: bool,
    last_render_sig: u64,
    pub status_banner: String,
}

impl SettingsWindow {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surface: None,
            is_open: false,
            is_closing: false,
            open_spring: SpringValue::with_params(0.0, 380.0, 27.0),
            tab: SettingsTab::Modules,
            selected_monitor: None,
            hits: Vec::new(),
            dragging: false,
            drag_start_cursor: [0, 0],
            drag_start_win: [120, 80],
            win_pos: [120, 80],
            win_size_dip: [DEFAULT_WIN_W_DIP, DEFAULT_WIN_H_DIP],
            resizing: None,
            resize_start_cursor: [0, 0],
            resize_start_rect: [120, 80, DEFAULT_WIN_W_DIP as i32, DEFAULT_WIN_H_DIP as i32],
            resize_cursor_kind: Arc::new(AtomicU8::new(0)),
            scale: 1.0,
            cursor_dip: None,
            autostart_enabled: false,
            autostart_shared: Arc::new(AtomicBool::new(false)),
            autostart_query_started: Arc::new(AtomicBool::new(false)),
            toggle_anim: HashMap::new(),
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll_y: 0.0,
            highlighted_pinned_idx: None,
            highlighted_dock_widget_id: None,
            highlighted_desktop_widget_id: None,
            cached_backdrops: Vec::new(),
            active_slider: None,
            active_theme_slider: None,
            editing_battery_device_id: None,
            editing_battery_name_buf: String::new(),
            wallpaper_paths: Vec::new(),
            current_wallpaper_path: None,
            search_query: String::new(),
            search_focused: false,
            search_selected: 0,
            user_themes: Vec::new(),
            theme_editor: ThemeEditorState::default(),
            diagnostics: DiagnosticsSnapshot::capture(0.0, false, false, 0),
            open_onboarding_requested: false,
            profiles: Vec::new(),
            editing_profile_name: false,
            editing_profile_name_buf: String::new(),
            dirty: true,
            was_animating: false,
            last_hovered_hit: None,
            last_grip_hot: false,
            last_render_sig: 0,
            status_banner: String::new(),
        }
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        if self.dragging
            || self.resizing.is_some()
            || self.active_slider.is_some()
            || self.active_theme_slider.is_some()
        {
            self.dragging = false;
            self.resizing = None;
            self.active_slider = None;
            self.active_theme_slider = None;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        self.finish_close();
        self.device = device;
        self.surface = None;
        self.cached_backdrops.clear();
        self.hits.clear();
        self.dirty = true;
        self.last_render_sig = 0;
    }

    #[allow(dead_code)]
    pub fn set_diagnostics(&mut self, snapshot: DiagnosticsSnapshot) {
        if self.diagnostics != snapshot {
            self.diagnostics = snapshot;
            if self.tab == SettingsTab::Updates {
                self.dirty = true;
            }
        }
    }

    #[allow(dead_code)]
    pub fn take_open_onboarding_request(&mut self) -> bool {
        std::mem::take(&mut self.open_onboarding_requested)
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn compute_render_sig(
        &self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        battery: &BatterySnapshot,
        tokens: &ThemeTokens,
        accent: [f32; 4],
    ) -> u64 {
        let mut hasher = DefaultHasher::new();
        std::mem::discriminant(&self.tab).hash(&mut hasher);
        self.selected_monitor.hash(&mut hasher);
        self.autostart_enabled.hash(&mut hasher);
        self.scroll_y.to_bits().hash(&mut hasher);
        self.target_scroll_y.to_bits().hash(&mut hasher);
        self.open_spring.value.to_bits().hash(&mut hasher);
        self.is_closing.hash(&mut hasher);
        self.status_banner.hash(&mut hasher);
        self.highlighted_pinned_idx.hash(&mut hasher);
        self.highlighted_dock_widget_id.hash(&mut hasher);
        self.highlighted_desktop_widget_id.hash(&mut hasher);
        self.editing_battery_device_id.hash(&mut hasher);
        self.editing_battery_name_buf.hash(&mut hasher);
        self.search_query.hash(&mut hasher);
        self.search_focused.hash(&mut hasher);
        self.search_selected.hash(&mut hasher);
        self.user_themes.len().hash(&mut hasher);
        for ut in &self.user_themes {
            ut.id.hash(&mut hasher);
            ut.name.hash(&mut hasher);
        }
        self.theme_editor.name_buf.hash(&mut hasher);
        self.theme_editor.editing_name.hash(&mut hasher);
        self.theme_editor.draft.dark.hash(&mut hasher);
        for v in self.theme_editor.draft.tint {
            v.to_bits().hash(&mut hasher);
        }
        self.theme_editor.draft.specular[3].to_bits().hash(&mut hasher);
        self.theme_editor.draft.text_primary[0].to_bits().hash(&mut hasher);
        self.theme_editor.draft.corner_radius.to_bits().hash(&mut hasher);
        self.theme_editor.draft.refraction_strength.to_bits().hash(&mut hasher);
        self.diagnostics.fps.to_bits().hash(&mut hasher);
        self.diagnostics.memory_mb.to_bits().hash(&mut hasher);
        self.diagnostics.kbd_hook_active.hash(&mut hasher);
        self.diagnostics.mouse_hook_active.hash(&mut hasher);
        self.diagnostics.device_lost_recoveries.hash(&mut hasher);
        cfg.live_refraction_enabled.hash(&mut hasher);
        cfg.enable_audio_visualizer.hash(&mut hasher);
        cfg.tiling.enabled.hash(&mut hasher);
        std::mem::discriminant(&cfg.tiling.default_layout).hash(&mut hasher);
        cfg.tiling.gap_px.hash(&mut hasher);
        cfg.tiling.hold_shift_to_tile.hash(&mut hasher);
        cfg.focus.work_minutes.hash(&mut hasher);
        cfg.focus.short_break_minutes.hash(&mut hasher);
        cfg.focus.long_break_minutes.hash(&mut hasher);
        cfg.focus.dim_secondary_widgets.hash(&mut hasher);
        cfg.dock.stacks.len().hash(&mut hasher);
        for st in &cfg.dock.stacks {
            st.id.hash(&mut hasher);
            st.name.hash(&mut hasher);
            st.folder_path.hash(&mut hasher);
        }
        std::mem::discriminant(&cfg.wallpaper.live_shader).hash(&mut hasher);
        cfg.wallpaper.video_path.hash(&mut hasher);
        self.profiles.hash(&mut hasher);
        self.editing_profile_name.hash(&mut hasher);
        self.editing_profile_name_buf.hash(&mut hasher);
        self.wallpaper_paths.len().hash(&mut hasher);
        self.current_wallpaper_path.hash(&mut hasher);
        if let Some(surf) = &self.surface {
            surf.width.hash(&mut hasher);
            surf.height.hash(&mut hasher);
        }
        tokens.id.hash(&mut hasher);
        for c in accent {
            c.to_bits().hash(&mut hasher);
        }
        monitors.len().hash(&mut hasher);
        for m in monitors {
            m.id.hash(&mut hasher);
            m.width.hash(&mut hasher);
            m.height.hash(&mut hasher);
        }
        battery.devices.len().hash(&mut hasher);
        for d in &battery.devices {
            d.id.hash(&mut hasher);
            d.percentage.hash(&mut hasher);
            d.is_charging.hash(&mut hasher);
            d.is_asleep.hash(&mut hasher);
        }
        // Hash active config sections quickly without heap allocation
        std::mem::discriminant(&cfg.language).hash(&mut hasher);
        std::mem::discriminant(&cfg.theme).hash(&mut hasher);
        cfg.active_custom_theme.hash(&mut hasher);
        cfg.active_profile.hash(&mut hasher);
        cfg.automation.battery_saver_enabled.hash(&mut hasher);
        cfg.automation.battery_reduce_blur.hash(&mut hasher);
        cfg.automation.battery_pause_wallpaper_rotation.hash(&mut hasher);
        cfg.automation.battery_target_theme.map(|t| std::mem::discriminant(&t)).hash(&mut hasher);
        std::mem::discriminant(&cfg.automation.theme_schedule_mode).hash(&mut hasher);
        std::mem::discriminant(&cfg.automation.day_theme).hash(&mut hasher);
        std::mem::discriminant(&cfg.automation.night_theme).hash(&mut hasher);
        cfg.automation.day_start_hour.hash(&mut hasher);
        cfg.automation.night_start_hour.hash(&mut hasher);
        std::mem::discriminant(&cfg.accent_mode).hash(&mut hasher);
        cfg.manual_accent_hex.hash(&mut hasher);
        cfg.glass.sync_all.hash(&mut hasher);
        cfg.glass.master.to_bits().hash(&mut hasher);
        cfg.glass.dock.to_bits().hash(&mut hasher);
        cfg.glass.widgets.to_bits().hash(&mut hasher);
        cfg.glass.launcher.to_bits().hash(&mut hasher);
        cfg.glass.popups.to_bits().hash(&mut hasher);
        cfg.glass.context_menu.to_bits().hash(&mut hasher);
        cfg.glass.settings.to_bits().hash(&mut hasher);
        cfg.taskbar.hide_native.hash(&mut hasher);
        cfg.dock.enabled.hash(&mut hasher);
        cfg.dock.clock_24h.hash(&mut hasher);
        cfg.dock.clock_show_seconds.hash(&mut hasher);
        cfg.dock.show_lyrics_in_dock.hash(&mut hasher);
        cfg.dock.weather_fahrenheit.hash(&mut hasher);
        cfg.dock.show_window_previews.hash(&mut hasher);
        cfg.dock.enable_drag_drop.hash(&mut hasher);
        cfg.dock.show_attention_badges.hash(&mut hasher);
        cfg.dock.show_progress_indicators.hash(&mut hasher);
        cfg.dock.pinned_apps.len().hash(&mut hasher);
        let hash_mon = |h: &mut DefaultHasher, m: &DockMonitorConfig| {
            m.enabled.hash(h);
            std::mem::discriminant(&m.position).hash(h);
            std::mem::discriminant(&m.visibility).hash(h);
            m.auto_hide_show_on_desktop.hash(h);
            m.adaptive_compact_bar.hash(h);
            m.widgets.len().hash(h);
            for w in &m.widgets {
                w.id.hash(h);
                w.visible.hash(h);
                std::mem::discriminant(&w.zone).hash(h);
            }
        };
        hash_mon(&mut hasher, &cfg.dock.default_monitor);
        cfg.dock.per_monitor.len().hash(&mut hasher);
        for (id, m) in &cfg.dock.per_monitor {
            id.hash(&mut hasher);
            hash_mon(&mut hasher, m);
        }
        cfg.dock.custom_buttons.len().hash(&mut hasher);
        cfg.launcher.enabled.hash(&mut hasher);
        std::mem::discriminant(&cfg.launcher.hotkey_mode).hash(&mut hasher);
        cfg.launcher.open_on_cursor_monitor.hash(&mut hasher);
        cfg.launcher.columns.hash(&mut hasher);
        cfg.launcher.enable_frecency.hash(&mut hasher);
        cfg.launcher.enable_open_windows_search.hash(&mut hasher);
        cfg.launcher.enable_file_search.hash(&mut hasher);
        cfg.launcher.enable_clipboard_history.hash(&mut hasher);
        cfg.launcher.persist_clipboard_history.hash(&mut hasher);
        cfg.launcher.enable_unit_converter.hash(&mut hasher);
        cfg.launcher.enable_currency_converter.hash(&mut hasher);
        cfg.widgets.enabled.hash(&mut hasher);
        cfg.widgets.edit_mode.hash(&mut hasher);
        cfg.widgets.snap_enabled.hash(&mut hasher);
        cfg.widgets.grid_size.hash(&mut hasher);
        cfg.widgets.instances.len().hash(&mut hasher);
        for w in &cfg.widgets.instances {
            w.id.hash(&mut hasher);
            w.visible.hash(&mut hasher);
        }
        cfg.wallpaper.enabled.hash(&mut hasher);
        std::mem::discriminant(&cfg.wallpaper.pack_mode).hash(&mut hasher);
        cfg.wallpaper.folder_path.hash(&mut hasher);
        cfg.wallpaper.rotate_interval_seconds.hash(&mut hasher);
        cfg.wallpaper.transition_duration_ms.hash(&mut hasher);
        std::mem::discriminant(&cfg.wallpaper.transition).hash(&mut hasher);
        cfg.wallpaper.online_sync_enabled.hash(&mut hasher);
        cfg.wallpaper.excluded_wallpapers.len().hash(&mut hasher);
        cfg.screensaver.enabled.hash(&mut hasher);
        std::mem::discriminant(&cfg.screensaver.style).hash(&mut hasher);
        cfg.screensaver.idle_timeout_seconds.hash(&mut hasher);
        cfg.screensaver.max_brightness.to_bits().hash(&mut hasher);
        cfg.screensaver.show_date.hash(&mut hasher);
        cfg.screensaver.show_seconds_arc.hash(&mut hasher);
        cfg.screensaver.oled_pixel_shift.hash(&mut hasher);
        cfg.battery.enabled.hash(&mut hasher);
        cfg.battery.hide_when_empty.hash(&mut hasher);
        cfg.battery.show_percentage_text.hash(&mut hasher);
        cfg.battery.auto_compact_when_crowded.hash(&mut hasher);
        cfg.battery.poll_interval_secs.hash(&mut hasher);
        cfg.battery.low_battery_threshold.hash(&mut hasher);
        cfg.battery.critical_battery_threshold.hash(&mut hasher);
        cfg.battery.visual_alert_enabled.hash(&mut hasher);
        cfg.battery.audio_alert_enabled.hash(&mut hasher);
        cfg.battery.full_charge_alert_enabled.hash(&mut hasher);
        cfg.battery.defer_alerts_in_fullscreen.hash(&mut hasher);
        cfg.battery.device_order.hash(&mut hasher);
        cfg.battery.device_configs.len().hash(&mut hasher);
        for (id, dc) in &cfg.battery.device_configs {
            id.hash(&mut hasher);
            dc.hidden.hash(&mut hasher);
            dc.mute_alerts.hash(&mut hasher);
            dc.custom_name.hash(&mut hasher);
            dc.low_threshold.hash(&mut hasher);
            dc.critical_threshold.hash(&mut hasher);
        }
        cfg.context_menu.desktop_enabled.hash(&mut hasher);
        std::mem::discriminant(&cfg.context_menu.scope).hash(&mut hasher);
        cfg.context_menu.show_open_section.hash(&mut hasher);
        cfg.context_menu.show_clipboard_section.hash(&mut hasher);
        cfg.context_menu.show_archive_section.hash(&mut hasher);
        cfg.context_menu.show_manage_section.hash(&mut hasher);
        cfg.context_menu.show_window_section.hash(&mut hasher);
        cfg.context_menu.show_tools_section.hash(&mut hasher);
        cfg.context_menu.show_miniglass_section.hash(&mut hasher);
        cfg.context_menu.show_classic_fallback.hash(&mut hasher);
        cfg.updater.enabled.hash(&mut hasher);
        cfg.updater.defer_in_fullscreen.hash(&mut hasher);
        hasher.finish()
    }

    fn glass_slider_value_from_x(dip_x: f32, track_x: f32, track_w: f32) -> f32 {
        let t = ((dip_x - track_x) / track_w.max(1.0)).clamp(0.0, 1.0);
        ((t * 100.0).round() / 100.0).clamp(0.0, 1.0)
    }

    fn set_glass_slider(
        cfg: &mut MiniGlassConfig,
        kind: GlassSliderKind,
        dip_x: f32,
        track_x: f32,
        track_w: f32,
    ) -> bool {
        let val = Self::glass_slider_value_from_x(dip_x, track_x, track_w);
        let slot = match kind {
            GlassSliderKind::Master => &mut cfg.glass.master,
            GlassSliderKind::Dock => &mut cfg.glass.dock,
            GlassSliderKind::Widgets => &mut cfg.glass.widgets,
            GlassSliderKind::Launcher => &mut cfg.glass.launcher,
            GlassSliderKind::Popups => &mut cfg.glass.popups,
            GlassSliderKind::ContextMenu => &mut cfg.glass.context_menu,
            GlassSliderKind::Settings => &mut cfg.glass.settings,
        };
        if (*slot - val).abs() > 0.001 {
            *slot = val;
            true
        } else {
            false
        }
    }

    fn backdrop_for_rect(
        backdrops: &[(MonitorInfo, SharedBackdrop)],
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> Option<&SharedBackdrop> {
        let cx = x + w / 2;
        let cy = y + h / 2;
        backdrops
            .iter()
            .find(|(m, _)| m.contains_point(cx, cy))
            .or_else(|| backdrops.first())
            .map(|(_, bd)| bd)
    }

    pub fn is_open(&self) -> bool {
        self.is_open && !self.is_closing
    }

    pub fn needs_render(&self) -> bool {
        self.is_open
    }

    pub fn refresh_backdrop(&mut self) {
        if !self.is_open() || self.dragging || self.resizing.is_some() {
            return;
        }
        if let Some(surf) = &mut self.surface {
            surf.refresh_backdrop_blur(2);
            self.dirty = true;
        }
    }

    pub fn hwnd(&self) -> Option<HWND> {
        if self.is_open {
            self.surface.as_ref().map(|s| s.hwnd)
        } else {
            None
        }
    }

    pub fn apply_shared_backdrop(&mut self, backdrop: &SharedBackdrop) {
        if !self.is_open() || self.dragging || self.resizing.is_some() {
            return;
        }
        if let Some(surf) = &mut self.surface {
            surf.set_shared_backdrop(
                backdrop,
                self.win_pos[0],
                self.win_pos[1],
                surf.width as i32,
                surf.height as i32,
            );
            self.dirty = true;
        }
    }

    pub fn apply_monitor_backdrops(&mut self, backdrops: &[(MonitorInfo, SharedBackdrop)]) {
        self.cached_backdrops = backdrops.to_vec();
        if !self.is_open() || self.dragging || self.resizing.is_some() || backdrops.is_empty() {
            return;
        }
        let Some(surf) = &mut self.surface else {
            return;
        };
        let cx = self.win_pos[0] + (surf.width as i32) / 2;
        let cy = self.win_pos[1] + (surf.height as i32) / 2;
        let matched = backdrops
            .iter()
            .find(|(m, _)| m.contains_point(cx, cy))
            .or_else(|| backdrops.first());
        if let Some((_, bd)) = matched {
            surf.set_shared_backdrop(
                bd,
                self.win_pos[0],
                self.win_pos[1],
                surf.width as i32,
                surf.height as i32,
            );
            self.dirty = true;
        }
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn open(&mut self, monitors: &[MonitorInfo]) -> Result<()> {
        if self.is_open && !self.is_closing {
            if let Some(surf) = &self.surface {
                unsafe {
                    let _ = SetForegroundWindow(surf.hwnd);
                }
            }
            return Ok(());
        }

        let cur_mon = cursor_monitor();
        let mon = cur_mon.as_ref().or_else(|| monitors.first());
        self.scale = mon.map(|m| m.scale_factor).unwrap_or(1.0);
        self.win_size_dip = clamp_settings_size_dip(
            self.win_size_dip[0],
            self.win_size_dip[1],
            mon,
            self.scale,
        );
        let w = (self.win_size_dip[0] * self.scale).round() as i32;
        let h = (self.win_size_dip[1] * self.scale).round() as i32;
        if let Some(m) = mon {
            self.win_pos = [
                m.work_x + (m.work_width - w) / 2,
                m.work_y + (m.work_height - h) / 2,
            ];
        }

        let resuming = self.is_open && self.is_closing;
        if !resuming {
            self.open_spring = SpringValue::with_params(0.0, 380.0, 27.0);
        } else {
            self.open_spring.stiffness = 380.0;
            self.open_spring.damping = 27.0;
        }
        self.is_closing = false;
        self.is_open = true;
        self.open_spring.set_target(1.0);

        if let Some(surf) = &mut self.surface {
            surf.set_bounds(self.win_pos[0], self.win_pos[1], w, h, self.scale)?;
            if !resuming {
                let _ = surf.render_frame(&[], |_, _, _| {});
                if let Some(bd) = Self::backdrop_for_rect(
                    &self.cached_backdrops,
                    self.win_pos[0],
                    self.win_pos[1],
                    w,
                    h,
                ) {
                    surf.set_shared_backdrop(bd, self.win_pos[0], self.win_pos[1], w, h);
                } else {
                    surf.refresh_backdrop_blur(2);
                }
            }
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
            }
        } else {
            let cursor_kind = self.resize_cursor_kind.clone();
            let on_msg = Box::new(
                move |_hwnd: HWND, msg: u32, _wparam: windows::Win32::Foundation::WPARAM, lparam: LPARAM| {
                    if msg == WM_SETCURSOR && (lparam.0 & 0xFFFF) as u32 == 1 {
                        let code = cursor_kind.load(Ordering::Relaxed);
                        if let Some(idc) = cursor_resource_for_code(code) {
                            unsafe {
                                if let Ok(hc) = LoadCursorW(None, idc) {
                                    let _ = SetCursor(hc);
                                    return Some(LRESULT(1));
                                }
                            }
                        }
                    }
                    None
                },
            );
            let mut surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassSettingsWindow",
                "MiniGlass Settings",
                WindowPlacement {
                    x: self.win_pos[0],
                    y: self.win_pos[1],
                    width: w,
                    height: h,
                    topmost: false,
                    click_through: false,
                    no_activate: false,
                },
                self.scale,
                Some(on_msg),
            )?;
            let _ = surf.render_frame(&[], |_, _, _| {});
            if let Some(bd) = Self::backdrop_for_rect(
                &self.cached_backdrops,
                self.win_pos[0],
                self.win_pos[1],
                w,
                h,
            ) {
                surf.set_shared_backdrop(bd, self.win_pos[0], self.win_pos[1], w, h);
            } else {
                surf.refresh_backdrop_blur(2);
            }
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
            }
            self.surface = Some(surf);
        }
        self.dirty = true;
        self.last_hovered_hit = None;
        self.refresh_profiles_and_themes();
        self.autostart_enabled = self.autostart_shared.load(Ordering::Relaxed);
        if !self.autostart_query_started.swap(true, Ordering::AcqRel) {
            let shared = self.autostart_shared.clone();
            std::thread::spawn(move || {
                shared.store(is_autostart_enabled(), Ordering::Relaxed);
            });
        }
        Ok(())
    }

    fn refresh_profiles_and_themes(&mut self) {
        let _ = ensure_default_profiles();
        self.profiles = list_profiles();
        self.user_themes = list_user_themes();
    }

    fn switch_tab(&mut self, tab: SettingsTab) {
        if self.tab != tab {
            self.tab = tab;
            self.active_slider = None;
            self.active_theme_slider = None;
            self.editing_battery_device_id = None;
            self.editing_battery_name_buf.clear();
            self.editing_profile_name = false;
            self.editing_profile_name_buf.clear();
            self.theme_editor.editing_name = false;
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.max_scroll_y = 0.0;
            self.dirty = true;
            self.last_hovered_hit = None;
        }
        if tab == SettingsTab::Themes {
            self.user_themes = list_user_themes();
        } else if tab == SettingsTab::Modules {
            let _ = ensure_default_profiles();
            self.profiles = list_profiles();
        }
    }

    #[allow(dead_code)]
    pub fn current_tab(&self) -> SettingsTab {
        self.tab
    }

    #[allow(dead_code)]
    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    #[allow(dead_code)]
    pub fn is_search_focused(&self) -> bool {
        self.search_focused
    }

    #[allow(dead_code)]
    pub fn search_selected(&self) -> usize {
        self.search_selected
    }

    pub fn toggle(&mut self, monitors: &[MonitorInfo]) -> Result<()> {
        if self.is_open() {
            self.close();
            Ok(())
        } else {
            self.open(monitors)
        }
    }

    pub fn open_tab(&mut self, tab: SettingsTab, monitors: &[MonitorInfo]) -> Result<()> {
        self.switch_tab(tab);
        self.open(monitors)
    }

    pub fn select_monitor_by_id(&mut self, monitor_id: &str, monitors: &[MonitorInfo]) {
        self.selected_monitor = monitors.iter().position(|m| m.id == monitor_id);
    }

    pub fn focus_dock_pinned_app(&mut self, index: usize) {
        self.highlighted_pinned_idx = Some(index);
        self.highlighted_dock_widget_id = None;
    }

    pub fn focus_dock_widget(&mut self, widget_id: &str) {
        self.highlighted_dock_widget_id = Some(widget_id.to_string());
        self.highlighted_pinned_idx = None;
    }

    pub fn focus_desktop_widget(&mut self, widget_id: &str) {
        self.highlighted_desktop_widget_id = Some(widget_id.to_string());
    }

    pub fn set_wallpaper_state(&mut self, paths: &[PathBuf], current: Option<&Path>) {
        if self.wallpaper_paths.as_slice() != paths {
            self.wallpaper_paths = paths.to_vec();
            self.dirty = true;
        }
        let next_cur = current.map(Path::to_path_buf);
        if self.current_wallpaper_path != next_cur {
            self.current_wallpaper_path = next_cur;
            self.dirty = true;
        }
    }

    pub fn handle_mouse_wheel(&mut self, delta: i16) {
        if !self.is_open || self.is_closing {
            return;
        }
        let step = -(delta as f32 / 120.0) * 64.0;
        self.target_scroll_y = (self.target_scroll_y + step).clamp(0.0, self.max_scroll_y);
        self.dirty = true;
    }

    pub fn close(&mut self) {
        if !self.is_open || self.is_closing {
            return;
        }
        self.editing_battery_device_id = None;
        self.editing_battery_name_buf.clear();
        self.editing_profile_name = false;
        self.editing_profile_name_buf.clear();
        self.search_focused = false;
        self.search_query.clear();
        self.search_selected = 0;
        if self.dragging || self.resizing.is_some() || self.active_slider.is_some() {
            self.dragging = false;
            self.resizing = None;
            self.active_slider = None;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        self.resize_cursor_kind.store(0, Ordering::Relaxed);
        self.cursor_dip = None;
        if let Some(s) = &mut self.surface {
            s.clear_live_drag_backdrop();
        }
        self.is_closing = true;
        self.dirty = true;
        self.open_spring.stiffness = 460.0;
        self.open_spring.damping = 42.0;
        self.open_spring.set_target(0.0);
    }

    fn finish_close(&mut self) {
        self.is_open = false;
        self.is_closing = false;
        self.active_slider = None;
        self.active_theme_slider = None;
        self.dirty = false;
        self.was_animating = false;
        self.open_spring.snap(0.0);
        if let Some(s) = &mut self.surface {
            s.clear_live_drag_backdrop();
            s.hide();
        }
    }

    pub fn handle_char(&mut self, ch: char, cfg: &mut MiniGlassConfig) -> SettingsEvent {
        if !self.is_open || self.is_closing {
            return SettingsEvent::None;
        }
        if self.editing_battery_device_id.is_some() {
            if ch == '\x08' {
                self.editing_battery_name_buf.pop();
                self.dirty = true;
                return SettingsEvent::None;
            }
            if ch == '\r' || ch == '\n' {
                self.dirty = true;
                return self.commit_battery_name_edit(cfg);
            }
            if !ch.is_control() && self.editing_battery_name_buf.chars().count() < 36 {
                self.editing_battery_name_buf.push(ch);
                self.dirty = true;
            }
            return SettingsEvent::None;
        }
        if self.editing_profile_name {
            if !ch.is_control() && self.editing_profile_name_buf.chars().count() < 32 {
                self.editing_profile_name_buf.push(ch);
                self.dirty = true;
            }
            return SettingsEvent::None;
        }
        if self.theme_editor.editing_name {
            if !ch.is_control() && self.theme_editor.name_buf.chars().count() < 32 {
                self.theme_editor.name_buf.push(ch);
                self.dirty = true;
            }
            return SettingsEvent::None;
        }
        if self.search_focused {
            if !ch.is_control() && self.search_query.chars().count() < 48 {
                self.search_query.push(ch);
                self.search_selected = 0;
                self.dirty = true;
            }
            return SettingsEvent::None;
        }
        SettingsEvent::None
    }

    pub fn handle_key(&mut self, vk: u16, cfg: &mut MiniGlassConfig) -> SettingsEvent {
        let (shift, ctrl) = unsafe {
            (
                GetKeyState(VK_SHIFT.0 as i32) < 0,
                GetKeyState(VK_CONTROL.0 as i32) < 0,
            )
        };
        self.handle_key_with_modifiers(vk as u32, shift, ctrl, cfg)
    }

    pub fn handle_key_with_modifiers(
        &mut self,
        vk: u32,
        shift: bool,
        ctrl: bool,
        cfg: &mut MiniGlassConfig,
    ) -> SettingsEvent {
        if !self.is_open || self.is_closing {
            return SettingsEvent::None;
        }
        if self.editing_battery_device_id.is_some() {
            match vk {
                0x0D => {
                    self.dirty = true;
                    return self.commit_battery_name_edit(cfg);
                }
                0x1B => {
                    self.editing_battery_device_id = None;
                    self.editing_battery_name_buf.clear();
                    self.dirty = true;
                    return SettingsEvent::None;
                }
                _ => return SettingsEvent::None,
            }
        }
        if self.editing_profile_name {
            match vk {
                0x08 => {
                    self.editing_profile_name_buf.pop();
                    self.dirty = true;
                }
                0x0D => {
                    self.dirty = true;
                    return self.commit_save_profile(cfg);
                }
                0x1B => {
                    self.editing_profile_name = false;
                    self.editing_profile_name_buf.clear();
                    self.dirty = true;
                }
                _ => {}
            }
            return SettingsEvent::None;
        }
        if self.theme_editor.editing_name {
            match vk {
                0x08 => {
                    self.theme_editor.name_buf.pop();
                    self.dirty = true;
                }
                0x0D => {
                    self.theme_editor.editing_name = false;
                    self.dirty = true;
                }
                0x1B => {
                    self.theme_editor.editing_name = false;
                    self.dirty = true;
                }
                _ => {}
            }
            return SettingsEvent::None;
        }

        // Ctrl+F focuses the global settings search bar
        if ctrl && vk == 0x46 {
            self.search_focused = true;
            self.search_selected = 0;
            self.dirty = true;
            return SettingsEvent::None;
        }

        match vk {
            0x1B => {
                // VK_ESCAPE: clears search text if non-empty, else closes Settings
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.search_selected = 0;
                    self.search_focused = false;
                    self.dirty = true;
                } else {
                    self.search_focused = false;
                    self.close();
                }
            }
            0x08 if self.search_focused => {
                // VK_BACK: deletes last char in search input when focused
                self.search_query.pop();
                self.search_selected = 0;
                self.dirty = true;
            }
            0x09 => {
                // VK_TAB: cycles tabs forward (or backward with Shift)
                let next_tab = if shift {
                    self.tab.prev()
                } else {
                    self.tab.next()
                };
                self.switch_tab(next_tab);
            }
            0x26 | 0x28 => {
                // VK_UP / VK_DOWN: navigate search results when searching, else cycle tabs
                let results = filter_search_entries(&self.search_query);
                if !self.search_query.trim().is_empty() {
                    let visible = results.len().min(7);
                    if visible > 0 {
                        if vk == 0x28 {
                            self.search_selected = (self.search_selected + 1) % visible;
                        } else {
                            self.search_selected = (self.search_selected + visible - 1) % visible;
                        }
                        self.dirty = true;
                    }
                } else {
                    let next_tab = if vk == 0x26 {
                        self.tab.prev()
                    } else {
                        self.tab.next()
                    };
                    self.switch_tab(next_tab);
                }
            }
            0x0D => {
                // VK_RETURN: jump directly to selected search result tab and clear search focus
                let results = filter_search_entries(&self.search_query);
                if !results.is_empty() {
                    let visible = results.len().min(7);
                    let idx = self.search_selected.min(visible - 1);
                    let entry = results[idx];
                    self.switch_tab(entry.tab);
                    self.search_focused = false;
                    self.search_query.clear();
                    self.search_selected = 0;
                    self.status_banner = format!(
                        "Opened: {} ({})",
                        entry.title,
                        entry.tab.display_name()
                    );
                    self.dirty = true;
                }
            }
            _ => {}
        }
        SettingsEvent::None
    }

    fn commit_save_profile(&mut self, cfg: &mut MiniGlassConfig) -> SettingsEvent {
        let raw_name = self.editing_profile_name_buf.trim().to_string();
        let name = if raw_name.is_empty() {
            let mut n = 1usize;
            loop {
                let candidate = format!("Custom {n}");
                let slug = profile_slug(&candidate);
                if !self.profiles.iter().any(|p| p == &slug) {
                    break candidate;
                }
                n += 1;
            }
        } else {
            raw_name
        };
        let slug = profile_slug(&name);
        self.editing_profile_name = false;
        self.editing_profile_name_buf.clear();
        cfg.active_profile = Some(slug.clone());
        match save_profile(&name, cfg) {
            Ok(()) => {
                self.profiles = list_profiles();
                self.status_banner = format!("Saved profile '{}'", format_profile_display_name(&slug));
                SettingsEvent::ConfigChanged
            }
            Err(err) => {
                self.status_banner = format!("Failed to save profile: {err}");
                SettingsEvent::None
            }
        }
    }

    fn commit_battery_name_edit(&mut self, cfg: &mut MiniGlassConfig) -> SettingsEvent {
        let Some(dev_id) = self.editing_battery_device_id.take() else {
            return SettingsEvent::None;
        };
        let trimmed = self.editing_battery_name_buf.trim().to_string();
        self.editing_battery_name_buf.clear();
        let entry = cfg.battery.device_configs.entry(dev_id).or_default();
        entry.custom_name = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        SettingsEvent::ConfigChanged
    }

    pub fn handle_mouse(
        &mut self,
        msg: u32,
        x_px: i32,
        y_px: i32,
        cfg: &mut MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> SettingsEvent {
        if !self.is_open || self.is_closing {
            return SettingsEvent::None;
        }
        let dip_x = x_px as f32 / self.scale.max(0.5);
        let dip_y = y_px as f32 / self.scale.max(0.5);
        if matches!(msg, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP) {
            self.cursor_dip = Some([dip_x, dip_y]);
        }

        if msg == WM_MOUSEMOVE {
            if let Some((kind, track_x, track_w)) = self.active_slider {
                if Self::set_glass_slider(cfg, kind, dip_x, track_x, track_w) {
                    self.dirty = true;
                }
                return SettingsEvent::None;
            }
            if let Some((field, track_x, track_w)) = self.active_theme_slider {
                let t = ((dip_x - track_x) / track_w.max(1.0)).clamp(0.0, 1.0);
                if self.theme_editor.set_slider_normalized(field, t) {
                    self.dirty = true;
                }
                return SettingsEvent::None;
            }
            if let Some(edge) = self.resizing {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                let s = self.scale.max(0.5);
                let mon = monitors
                    .iter()
                    .find(|m| m.contains_point(self.resize_start_rect[0] + self.resize_start_rect[2] / 2, self.resize_start_rect[1] + self.resize_start_rect[3] / 2))
                    .or_else(|| monitors.first());
                let [max_w_dip, max_h_dip] = clamp_settings_size_dip(10000.0, 10000.0, mon, s);
                let min_w_px = (MIN_WIN_W_DIP.min(max_w_dip) * s).round() as i32;
                let min_h_px = (MIN_WIN_H_DIP.min(max_h_dip) * s).round() as i32;
                let max_w_px = (max_w_dip * s).round() as i32;
                let max_h_px = (max_h_dip * s).round() as i32;
                let next = compute_resized_rect(
                    edge,
                    self.resize_start_rect,
                    [pt.x - self.resize_start_cursor[0], pt.y - self.resize_start_cursor[1]],
                    [min_w_px, min_h_px],
                    [max_w_px, max_h_px],
                );
                let cur_w = self.surface.as_ref().map(|sf| sf.width as i32).unwrap_or(0);
                let cur_h = self.surface.as_ref().map(|sf| sf.height as i32).unwrap_or(0);
                if next[0] != self.win_pos[0]
                    || next[1] != self.win_pos[1]
                    || next[2] != cur_w
                    || next[3] != cur_h
                {
                    self.win_pos = [next[0], next[1]];
                    self.win_size_dip = [next[2] as f32 / s, next[3] as f32 / s];
                    self.dirty = true;
                    if let Some(surf) = &mut self.surface {
                        let _ = surf.set_bounds(next[0], next[1], next[2], next[3], self.scale);
                        if let Some(bd) = Self::backdrop_for_rect(
                            &self.cached_backdrops,
                            next[0],
                            next[1],
                            next[2],
                            next[3],
                        ) {
                            surf.set_shared_backdrop(bd, next[0], next[1], next[2], next[3]);
                        } else {
                            surf.update_live_drag_position(next[0], next[1]);
                        }
                    }
                }
                return SettingsEvent::None;
            }
            if !self.dragging {
                let hovered_hit = self.hits.iter().rposition(|h| {
                    dip_x >= h.rect[0]
                        && dip_x <= h.rect[0] + h.rect[2]
                        && dip_y >= h.rect[1]
                        && dip_y <= h.rect[1] + h.rect[3]
                });
                let (code, grip_hot) = self
                    .surface
                    .as_ref()
                    .map(|sf| {
                        let s = self.scale.max(0.5);
                        let dw = sf.width as f32 / s;
                        let dh = sf.height as f32 / s;
                        let c = hit_test_resize_edge(dip_x, dip_y, dw, dh)
                            .map(ResizeEdge::cursor_code)
                            .unwrap_or(0);
                        let g = dip_x >= dw - 28.0 && dip_y >= dh - 28.0;
                        (c, g)
                    })
                    .unwrap_or((0, false));
                let prev_code = self.resize_cursor_kind.swap(code, Ordering::Relaxed);
                if hovered_hit != self.last_hovered_hit
                    || grip_hot != self.last_grip_hot
                    || code != prev_code
                {
                    self.last_hovered_hit = hovered_hit;
                    self.last_grip_hot = grip_hot;
                    self.dirty = true;
                }
                if let Some(idc) = cursor_resource_for_code(code) {
                    unsafe {
                        if let Ok(hc) = LoadCursorW(None, idc) {
                            let _ = SetCursor(hc);
                        }
                    }
                }
            }
        } else if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
            if let Some((kind, track_x, track_w)) = self.active_slider.take() {
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    Self::set_glass_slider(cfg, kind, dip_x, track_x, track_w);
                }
                self.dirty = true;
                return SettingsEvent::ConfigChanged;
            }
            if let Some((field, track_x, track_w)) = self.active_theme_slider.take() {
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let t = ((dip_x - track_x) / track_w.max(1.0)).clamp(0.0, 1.0);
                    self.theme_editor.set_slider_normalized(field, t);
                }
                self.dirty = true;
                return SettingsEvent::None;
            }
            if self.resizing.take().is_some() {
                self.resize_cursor_kind.store(0, Ordering::Relaxed);
                self.dirty = true;
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                if let Some(s) = &mut self.surface {
                    let w = s.width as i32;
                    let h = s.height as i32;
                    if let Some(bd) = Self::backdrop_for_rect(
                        &self.cached_backdrops,
                        self.win_pos[0],
                        self.win_pos[1],
                        w,
                        h,
                    ) {
                        s.clear_live_drag_backdrop();
                        s.set_shared_backdrop(bd, self.win_pos[0], self.win_pos[1], w, h);
                    } else {
                        s.end_live_drag_backdrop(2);
                    }
                }
                return SettingsEvent::None;
            }
        }

        if msg == WM_LBUTTONDOWN {
            self.dirty = true;
            let edge_hit = self.surface.as_ref().and_then(|sf| {
                let s = self.scale.max(0.5);
                hit_test_resize_edge(dip_x, dip_y, sf.width as f32 / s, sf.height as f32 / s)
            });
            if let Some(edge) = edge_hit {
                let mut pt = POINT::default();
                let use_gdi_drag = self.cached_backdrops.is_empty();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                if let Some(s) = &mut self.surface {
                    let w = s.width as i32;
                    let h = s.height as i32;
                    self.resize_start_rect = [self.win_pos[0], self.win_pos[1], w, h];
                    if use_gdi_drag {
                        s.begin_live_drag_backdrop(2);
                    }
                    unsafe {
                        SetCapture(s.hwnd);
                    }
                }
                self.resizing = Some(edge);
                self.resize_start_cursor = [pt.x, pt.y];
                self.resize_cursor_kind.store(edge.cursor_code(), Ordering::Relaxed);
                return SettingsEvent::None;
            }
            for h in self.hits.iter().rev() {
                if dip_x >= h.rect[0]
                    && dip_x <= h.rect[0] + h.rect[2]
                    && dip_y >= h.rect[1]
                    && dip_y <= h.rect[1] + h.rect[3]
                {
                    if !matches!(
                        h.btn,
                        HitBtn::FocusSearch
                            | HitBtn::ClearSearch
                            | HitBtn::SelectSearchResult { .. }
                    ) {
                        self.search_focused = false;
                    }
                    if !matches!(
                        h.btn,
                        HitBtn::StartEditProfileName | HitBtn::SaveCurrentProfile
                    ) {
                        self.editing_profile_name = false;
                    }
                    if !matches!(
                        h.btn,
                        HitBtn::ThemeEditorStartEditName | HitBtn::ThemeEditorSaveJson
                    ) {
                        self.theme_editor.editing_name = false;
                    }
                    if let HitBtn::GlassSlider {
                        kind,
                        track_x,
                        track_w,
                    } = h.btn
                    {
                        self.active_slider = Some((kind, track_x, track_w));
                        if let Some(s) = &self.surface {
                            unsafe {
                                SetCapture(s.hwnd);
                            }
                        }
                        Self::set_glass_slider(cfg, kind, dip_x, track_x, track_w);
                        return SettingsEvent::None;
                    }
                    if let HitBtn::ThemeEditorSlider {
                        field,
                        track_x,
                        track_w,
                    } = h.btn
                    {
                        self.active_theme_slider = Some((field, track_x, track_w));
                        if let Some(s) = &self.surface {
                            unsafe {
                                SetCapture(s.hwnd);
                            }
                        }
                        let t = ((dip_x - track_x) / track_w.max(1.0)).clamp(0.0, 1.0);
                        self.theme_editor.set_slider_normalized(field, t);
                        self.dirty = true;
                        return SettingsEvent::None;
                    }
                    return self.apply_btn(h.btn.clone(), cfg, monitors);
                }
            }
            self.search_focused = false;
            self.editing_profile_name = false;
            self.theme_editor.editing_name = false;
            if dip_y <= 54.0 {
                let mut pt = POINT::default();
                let use_gdi_drag = self.cached_backdrops.is_empty();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    if let Some(s) = &mut self.surface {
                        if use_gdi_drag {
                            s.begin_live_drag_backdrop(2);
                        }
                        SetCapture(s.hwnd);
                    }
                }
                self.dragging = true;
                self.drag_start_cursor = [pt.x, pt.y];
                self.drag_start_win = self.win_pos;
            }
        } else if msg == WM_MOUSEMOVE && self.dragging {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let next_x = self.drag_start_win[0] + (pt.x - self.drag_start_cursor[0]);
            let next_y = self.drag_start_win[1] + (pt.y - self.drag_start_cursor[1]);
            if next_x != self.win_pos[0] || next_y != self.win_pos[1] {
                self.win_pos = [next_x, next_y];
                self.dirty = true;
                if let Some(s) = &mut self.surface {
                    s.set_position(self.win_pos[0], self.win_pos[1]);
                    if let Some(bd) = Self::backdrop_for_rect(
                        &self.cached_backdrops,
                        self.win_pos[0],
                        self.win_pos[1],
                        s.width as i32,
                        s.height as i32,
                    ) {
                        s.set_shared_backdrop(
                            bd,
                            self.win_pos[0],
                            self.win_pos[1],
                            s.width as i32,
                            s.height as i32,
                        );
                    } else {
                        s.update_live_drag_position(self.win_pos[0], self.win_pos[1]);
                    }
                }
            }
        } else if (msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED) && self.dragging {
            // Clear dragging before ReleaseCapture so the synchronous WM_CAPTURECHANGED
            // does not re-enter and trigger a duplicate backdrop recapture.
            self.dragging = false;
            self.dirty = true;
            let moved = self.win_pos != self.drag_start_win;
            if msg == WM_LBUTTONUP {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            if let Some(s) = &mut self.surface {
                if let Some(bd) = Self::backdrop_for_rect(
                    &self.cached_backdrops,
                    self.win_pos[0],
                    self.win_pos[1],
                    s.width as i32,
                    s.height as i32,
                ) {
                    s.clear_live_drag_backdrop();
                    s.set_shared_backdrop(
                        bd,
                        self.win_pos[0],
                        self.win_pos[1],
                        s.width as i32,
                        s.height as i32,
                    );
                } else if moved {
                    s.end_live_drag_backdrop(2);
                } else {
                    s.clear_live_drag_backdrop();
                }
            }
        }
        SettingsEvent::None
    }

    fn apply_btn(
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
                if let Some(path) = pick_export_toml_path(hwnd) {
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
                if let Some(path) = pick_import_toml_path(hwnd) {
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
                let picked = browse_for_folder(hwnd);
                let idx = cfg.dock.stacks.len() + 1;
                let (name, folder_path) = if let Some(dir) = picked {
                    let folder_name = std::path::Path::new(&dir)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Folder")
                        .to_string();
                    (folder_name, dir)
                } else {
                    ("Downloads".to_string(), String::new())
                };
                cfg.dock.stacks.push(DockStackConfig {
                    id: format!("stack-{idx}"),
                    name: name.clone(),
                    folder_path,
                    max_items: 12,
                });
                self.status_banner = format!("{}: {name}", tr(cfg.language, "stacks.add"));
                SettingsEvent::ConfigChanged
            }
            HitBtn::PickDockStackFolder(idx) => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                if let Some(dir) = browse_for_folder(hwnd) {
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
                if let Some(folder) = browse_for_folder(hwnd) {
                    cfg.wallpaper.folder_path = folder;
                    cfg.wallpaper.pack_mode = WallpaperPackMode::CustomFolder;
                    cfg.wallpaper.enabled = true;
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::PrevWallpaper => SettingsEvent::PrevWallpaper,
            HitBtn::NextWallpaper => SettingsEvent::NextWallpaper,
            HitBtn::SelectWallpaper(idx) => SettingsEvent::SelectWallpaper(idx),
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
                if let Some(path) = pick_video_file_path(hwnd) {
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
                if let Some(path) = pick_export_diagnostics_zip_path(hwnd) {
                    match export_diagnostics_zip_from_dir(
                        &path,
                        cfg,
                        &MiniGlassConfig::config_dir(),
                        Some(&self.diagnostics),
                    ) {
                        Ok(()) => {
                            self.status_banner = format!(
                                "{}: {}",
                                tr(cfg.language, "diagnostics.exported"),
                                path.display()
                            );
                        }
                        Err(err) => {
                            self.status_banner = format!(
                                "{}: {err}",
                                tr(cfg.language, "diagnostics.export_failed")
                            );
                        }
                    }
                }
                self.dirty = true;
                SettingsEvent::None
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

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        battery: &BatterySnapshot,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        time_sec: f32,
        dt: f32,
    ) -> Result<bool> {
        if !self.is_open {
            return Ok(false);
        }
        if self.surface.is_none() {
            return Ok(false);
        }

        let latest_auto = self.autostart_shared.load(Ordering::Relaxed);
        if latest_auto != self.autostart_enabled {
            self.autostart_enabled = latest_auto;
            self.dirty = true;
        }
        let sig = self.compute_render_sig(cfg, monitors, battery, tokens, accent);
        let animating_scroll = (self.scroll_y - self.target_scroll_y).abs() > 0.35;
        let animating_spring = self.open_spring.is_active() || self.is_closing;
        if !self.dirty
            && !self.was_animating
            && !animating_scroll
            && !animating_spring
            && sig == self.last_render_sig
        {
            return Ok(false);
        }

        let mut any_anim = self.open_spring.step(dt);
        if self.is_closing && self.open_spring.value <= 0.02 {
            self.finish_close();
            return Ok(false);
        }
        if self.is_closing {
            any_anim = true;
        }

        let raw_t = self.open_spring.value;
        let alpha_t = raw_t.clamp(0.0, 1.0);
        let scale_anim = (0.91 + 0.09 * raw_t).clamp(0.86, 1.008);
        let y_shift_dip = (1.0 - raw_t) * 16.0;
        let animated_transform = (scale_anim - 1.0).abs() > 0.0005
            || y_shift_dip.abs() > 0.05
            || alpha_t < 0.995;

        self.target_scroll_y = self.target_scroll_y.clamp(0.0, self.max_scroll_y);
        if (self.scroll_y - self.target_scroll_y).abs() > 0.35 && dt > 0.0 {
            let rate = 1.0 - (-18.0 * dt.clamp(0.001, 0.05)).exp();
            self.scroll_y += (self.target_scroll_y - self.scroll_y) * rate;
            if (self.scroll_y - self.target_scroll_y).abs() <= 0.35 {
                self.scroll_y = self.target_scroll_y;
            } else {
                any_anim = true;
            }
        } else {
            self.scroll_y = self.target_scroll_y;
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);

        let surf = self.surface.as_mut().expect("checked is_some");
        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let mut glass = make_settings_glass_uniform(
            tokens,
            accent,
            cfg.glass.effective_settings(),
            sw,
            sh,
            self.scale,
            time_sec,
        );
        if animated_transform {
            let cx_px = sw * 0.5;
            let cy_px = sh * 0.5;
            let orig_cx = glass.panel_origin[0] + glass.panel_size[0] * 0.5;
            let orig_cy = glass.panel_origin[1] + glass.panel_size[1] * 0.5;
            let new_w = (glass.panel_size[0] * scale_anim).max(16.0);
            let new_h = (glass.panel_size[1] * scale_anim).max(16.0);
            let new_cx = cx_px + (orig_cx - cx_px) * scale_anim;
            let new_cy = cy_px + (orig_cy - cy_px) * scale_anim + y_shift_dip * self.scale;
            glass.panel_origin = [new_cx - new_w * 0.5, new_cy - new_h * 0.5];
            glass.panel_size = [new_w, new_h];
            glass.corner_radius *= scale_anim;
            glass.tint_color[3] *= alpha_t;
            glass.specular_color[3] *= alpha_t;
            glass.accent_color[3] *= alpha_t;
            glass.blur_mix *= alpha_t;
            glass.refraction_strength *= alpha_t;
            glass.chromatic_strength *= alpha_t;
            glass.noise_dither *= alpha_t;
            if !self.is_closing && alpha_t < 0.99 {
                glass.cursor_pos = [sw * alpha_t, sh * (0.15 + 0.55 * alpha_t)];
                glass.hover_progress = 0.10 + 0.50 * (1.0 - alpha_t);
            }
        }

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let banner = self.status_banner.clone();
        let hl_dock_wid = self.highlighted_dock_widget_id.clone();
        let hl_desk_wid = self.highlighted_desktop_widget_id.clone();
        let edit_batt_id = self.editing_battery_device_id.clone();
        let edit_batt_buf = self.editing_battery_name_buf.clone();
        let wp_paths = self.wallpaper_paths.clone();
        let cur_wp = self.current_wallpaper_path.clone();
        let search_q = self.search_query.clone();
        let user_themes = self.user_themes.clone();
        let theme_editor = self.theme_editor.clone();
        let diagnostics = self.diagnostics.clone();
        let profiles = self.profiles.clone();
        let edit_prof_buf = self.editing_profile_name_buf.clone();
        let view = SettingsViewState {
            tab: self.tab,
            sel_mon: self.selected_monitor,
            banner: &banner,
            autostart: self.autostart_enabled,
            cursor_dip: self.cursor_dip,
            scroll_y: self.scroll_y,
            highlighted_pinned_idx: self.highlighted_pinned_idx,
            highlighted_dock_widget_id: hl_dock_wid.as_deref(),
            highlighted_desktop_widget_id: hl_desk_wid.as_deref(),
            editing_battery_device_id: edit_batt_id.as_deref(),
            editing_battery_name_buf: &edit_batt_buf,
            wallpaper_paths: &wp_paths,
            current_wallpaper_path: cur_wp.as_deref(),
            search_query: &search_q,
            search_focused: self.search_focused,
            search_selected: self.search_selected,
            user_themes: &user_themes,
            theme_editor: &theme_editor,
            diagnostics: &diagnostics,
            profiles: &profiles,
            editing_profile_name: self.editing_profile_name,
            editing_profile_name_buf: &edit_prof_buf,
        };
        let toggle_anim = &mut self.toggle_anim;
        let hits = &mut self.hits;
        hits.clear();
        let mut next_max_scroll = 0.0f32;

        let _ = surf.render_frame_deferred_commit(&[glass], |ctx, dip_w, dip_h| {
            if animated_transform {
                unsafe {
                    let mat = Matrix3x2 {
                        M11: scale_anim,
                        M12: 0.0,
                        M21: 0.0,
                        M22: scale_anim,
                        M31: dip_w * 0.5 * (1.0 - scale_anim),
                        M32: dip_h * 0.5 * (1.0 - scale_anim) + y_shift_dip,
                    };
                    ctx.SetTransform(&mat);
                    if alpha_t < 0.995 {
                        let params = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: D2D_RECT_F {
                                left: -4000.0,
                                top: -4000.0,
                                right: 4000.0,
                                bottom: 4000.0,
                            },
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: alpha_t,
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                            ..Default::default()
                        };
                        ctx.PushLayer(&params, None);
                    }
                }
            }
            draw_settings_d2d(
                ctx,
                &dwrite,
                &d2d_factory,
                dip_w,
                dip_h,
                cfg,
                monitors,
                battery,
                tokens,
                accent,
                &view,
                dt,
                toggle_anim,
                &mut any_anim,
                &mut next_max_scroll,
                hits,
            );
            if animated_transform {
                unsafe {
                    if alpha_t < 0.995 {
                        ctx.PopLayer();
                    }
                    ctx.SetTransform(&Matrix3x2::identity());
                }
            }
        })?;
        self.max_scroll_y = next_max_scroll;
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, self.max_scroll_y);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        self.dirty = false;
        self.was_animating = any_anim;
        self.last_render_sig = sig;
        Ok(any_anim)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_settings_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cfg: &MiniGlassConfig,
    monitors: &[MonitorInfo],
    battery: &BatterySnapshot,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    view: &SettingsViewState<'_>,
    dt: f32,
    toggle_anim: &mut HashMap<&'static str, f32>,
    any_anim: &mut bool,
    max_scroll_y: &mut f32,
    hits: &mut Vec<HitZone>,
) {
    let tab = view.tab;
    let banner = view.banner;
    let cursor_dip = view.cursor_dip;
    let scroll_y = view.scroll_y;
    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let pad = UiTokens::SHADOW_PAD;
    let soft_group = surface_fill(tokens, if tokens.dark { 0.068 } else { 0.072 });
    let card_border = hairline_color(tokens, if tokens.oled_pure { 0.16 } else { 0.12 });
    let row_divider = hairline_color(tokens, 0.085);
    let rail_divider = hairline_color(tokens, 0.12);

    // Subtle sidebar rail backdrop clipped cleanly to the vertical hairline
    let sidebar_w = 216.0;
    unsafe {
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: pad,
                top: pad,
                right: pad + sidebar_w,
                bottom: dip_h - pad,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }
    draw_glass_pill(
        ctx,
        [pad, pad, sidebar_w + 26.0, dip_h - pad * 2.0],
        22.0,
        if tokens.oled_pure {
            [1.0, 1.0, 1.0, 0.025]
        } else if tokens.dark {
            [0.0, 0.0, 0.0, 0.16]
        } else {
            [0.08, 0.12, 0.20, 0.045]
        },
        [0.0; 4],
        0.0,
    );
    unsafe {
        ctx.PopAxisAlignedClip();
    }
    draw_hairline_v(ctx, pad + sidebar_w, pad + 2.0, dip_h - pad * 2.0 - 4.0, rail_divider);

    // Brand mark + title in sidebar header
    let lang = cfg.language;
    draw_brand_mark(ctx, [pad + 18.0, pad + 18.0, 24.0, 24.0], accent, tokens.specular);
    draw_text(
        ctx,
        dwrite,
        tr(lang, "settings.title"),
        [pad + 50.0, pad + 15.0, 148.0, 22.0],
        13.8,
        600,
        pri,
        false,
        true,
    );
    draw_text(
        ctx,
        dwrite,
        tr(lang, "settings.subtitle"),
        [pad + 50.0, pad + 35.0, 148.0, 16.0],
        10.2,
        500,
        sec,
        false,
        true,
    );

    // Close button in top-right
    let close_r = [dip_w - pad - 40.0, pad + 16.0, 28.0, 28.0];
    let close_hov = pt_in(cursor_dip, close_r);
    draw_glass_pill(
        ctx,
        close_r,
        9.0,
        surface_fill(tokens, if close_hov { 0.16 } else { 0.08 }),
        hairline_color(tokens, if close_hov { 0.22 } else { 0.12 }),
        0.75,
    );
    draw_close_icon(ctx, d2d_factory, close_r, pri);
    hits.push(HitZone {
        rect: close_r,
        btn: HitBtn::Close,
    });

    // Left Sidebar Tabs with monochrome vector icons
    let tabs = SettingsTab::all();
    let mut ty = pad + 68.0;
    for t in tabs {
        let label = t.localized_short_name(lang);
        let r = [pad + 12.0, ty, sidebar_w - 24.0, 38.0];
        let active = t == tab;
        let hovered = !active && pt_in(cursor_dip, r);
        if active {
            draw_glass_pill(
                ctx,
                r,
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }],
                [accent[0], accent[1], accent[2], 0.34],
                0.75,
            );
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 9.0, 3.0, 20.0],
                1.5,
                accent,
                [0.0; 4],
                0.0,
            );
        } else if hovered {
            draw_glass_pill(ctx, r, 10.0, surface_fill(tokens, 0.06), [0.0; 4], 0.0);
        }
        let icon_col = if active {
            if tokens.dark { pri } else { accent }
        } else {
            sec
        };
        draw_tab_icon(
            ctx,
            d2d_factory,
            t,
            [r[0] + 13.0, r[1] + 10.0, 18.0, 18.0],
            icon_col,
        );
        draw_text(
            ctx,
            dwrite,
            label,
            [r[0] + 38.0, r[1] + 10.0, r[2] - 46.0, 18.0],
            12.8,
            if active { 600 } else { 500 },
            if active { pri } else { sec },
            false,
            false,
        );
        hits.push(HitZone {
            rect: r,
            btn: HitBtn::Tab(t),
        });
        ty += 44.0;
    }

    // Installed version at the bottom-left of the sidebar
    let version_y = (dip_h - pad - 30.0).max(ty + 10.0);
    draw_hairline_h(
        ctx,
        pad + 18.0,
        version_y - 10.0,
        sidebar_w - 36.0,
        row_divider,
    );
    draw_text(
        ctx,
        dwrite,
        &sidebar_version_label(),
        [pad + 18.0, version_y, sidebar_w - 36.0, 18.0],
        11.2,
        500,
        sec,
        false,
        false,
    );

    // Content Area
    let cx = pad + sidebar_w + 24.0;
    let cw = dip_w - cx - pad - 22.0;

    // Top global search bar (left of Close button)
    let search_rect = [cx, pad + 15.0, (cw - 42.0).max(160.0), 30.0];
    draw_search_bar(
        ctx,
        dwrite,
        d2d_factory,
        hits,
        search_rect,
        view.search_query,
        view.search_focused,
        lang,
        tokens,
        accent,
        cursor_dip,
    );

    let header_y = pad + 54.0;

    let tab_title = tab.localized_title(lang);
    let tab_sub = match tab {
        SettingsTab::Modules => tr(lang, "settings.language_desc"),
        SettingsTab::Themes => tr(lang, "automation.subtitle"),
        SettingsTab::Dock => tr(lang, "settings.hide_taskbar_desc"),
        SettingsTab::Launcher => tr(lang, "launcher.search_placeholder"),
        SettingsTab::Widgets => tr(lang, "widgets.title"),
        SettingsTab::ContextMenu => tr(lang, "context_menu.desktop_enabled"),
        SettingsTab::Battery => tr(lang, "widgets.battery"),
        SettingsTab::WallpaperOled => tr(lang, "wallpaper.title"),
        SettingsTab::Updates => tr(lang, "settings.subtitle"),
    };
    draw_text(ctx, dwrite, tab_title, [cx, header_y, cw - 104.0, 24.0], 18.0, 600, pri, false, false);
    draw_text(ctx, dwrite, tab_sub, [cx, header_y + 23.0, cw - 104.0, 17.0], 11.4, 400, sec, false, true);

    // Compact Reset Tab button in tab header
    let reset_r = [cx + cw - 92.0, header_y + 7.0, 92.0, 26.0];
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        reset_r,
        tr(lang, "common.reset"),
        HitBtn::ResetCurrentTab,
        tokens,
        accent,
        false,
        false,
        cursor_dip,
        0.0,
        dip_h,
    );

    let vp = ScrollViewport {
        top: header_y + 48.0,
        bottom: dip_h - pad - if !banner.is_empty() && tab != SettingsTab::Updates { 34.0 } else { 14.0 },
    };
    let cy = vp.top - scroll_y;

    unsafe {
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: cx - 6.0,
                top: vp.top,
                right: cx + cw + 12.0,
                bottom: vp.bottom,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    let mut tab_ctx = TabDrawCtx {
        ctx,
        dwrite,
        d2d_factory,
        cfg,
        monitors,
        battery,
        tokens,
        accent,
        view,
        vp,
        cx,
        cw,
        cy,
        dt,
        pri,
        sec,
        soft_group,
        card_border,
        row_divider,
        toggle_anim,
        any_anim,
        hits,
    };

    match tab {
        SettingsTab::Modules => tab_modules::draw(&mut tab_ctx),
        SettingsTab::Themes => tab_themes::draw(&mut tab_ctx),
        SettingsTab::Dock => tab_dock::draw(&mut tab_ctx),
        SettingsTab::Launcher => tab_launcher::draw(&mut tab_ctx),
        SettingsTab::Widgets => tab_widgets::draw(&mut tab_ctx),
        SettingsTab::ContextMenu => tab_context_menu::draw(&mut tab_ctx),
        SettingsTab::WallpaperOled => tab_wallpaper::draw(&mut tab_ctx),
        SettingsTab::Battery => tab_battery::draw(&mut tab_ctx),
        SettingsTab::Updates => tab_updates::draw(&mut tab_ctx),
    }

    let cy = tab_ctx.cy;

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let content_h = (cy + scroll_y) - vp.top;
    let viewport_h = (vp.bottom - vp.top).max(1.0);
    *max_scroll_y = (content_h - viewport_h).max(0.0);
    if *max_scroll_y > 1.0 {
        let track_x = cx + cw + 5.0;
        let thumb_h = (viewport_h * (viewport_h / content_h)).clamp(28.0, viewport_h);
        let frac = (scroll_y / *max_scroll_y).clamp(0.0, 1.0);
        let thumb_y = vp.top + (viewport_h - thumb_h) * frac;
        draw_glass_pill(
            ctx,
            [track_x, vp.top, 4.0, viewport_h],
            2.0,
            surface_fill(tokens, 0.04),
            [0.0; 4],
            0.0,
        );
        draw_glass_pill(
            ctx,
            [track_x, thumb_y, 4.0, thumb_h],
            2.0,
            [accent[0], accent[1], accent[2], 0.45],
            [0.0; 4],
            0.0,
        );
    }

    if !banner.is_empty() && tab != SettingsTab::Updates {
        draw_text(ctx, dwrite, banner, [cx, dip_h - pad - 28.0, cw, 20.0], 12.0, 500, accent, false, false);
    }

    // Floating live search dropdown (drawn last so it overlays content and captures clicks first)
    draw_search_dropdown(
        ctx,
        dwrite,
        hits,
        search_rect,
        view.search_query,
        view.search_selected,
        lang,
        tokens,
        accent,
        cursor_dip,
    );

    // Subtle diagonal resize grip in bottom-right corner
    let grip_hot = cursor_dip.is_some_and(|[gx, gy]| {
        gx >= dip_w - pad - RESIZE_CORNER_DIP && gy >= dip_h - pad - RESIZE_CORNER_DIP
    });
    let grip_col = hairline_color(tokens, if grip_hot { 0.45 } else { 0.22 });
    if let Ok(brush) = unsafe { ctx.CreateSolidColorBrush(&d2d_color(grip_col), None) } {
        let rx = dip_w - pad - 7.0;
        let ry = dip_h - pad - 7.0;
        unsafe {
            for offset in [4.0f32, 8.0, 12.0] {
                ctx.DrawLine(
                    D2D_POINT_2F { x: rx - offset, y: ry },
                    D2D_POINT_2F { x: rx, y: ry - offset },
                    &brush,
                    1.2,
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::config::ScreensaverStyle;
    use miniglass_core::{ThemeId, WallpaperTransition};
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    #[test]
    fn settings_drag_release_clears_state_and_stays_visible() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "mon0".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();

        win.open(&monitors).expect("open settings");
        let hwnd = win.surface.as_ref().expect("surface").hwnd;
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        // Simulate titlebar press and drag release
        win.handle_mouse(WM_LBUTTONDOWN, 120, 24, &mut cfg, &monitors);
        assert!(win.dragging);

        // Simulate window moved before mouse-up
        win.win_pos[0] += 40;
        win.win_pos[1] += 20;
        win.handle_mouse(WM_LBUTTONUP, 160, 44, &mut cfg, &monitors);
        assert!(!win.dragging);
        assert!(
            unsafe { IsWindowVisible(hwnd).as_bool() },
            "settings window must remain visible on drag release"
        );

        // Subsequent WM_CAPTURECHANGED must be a no-op once dragging is false
        win.handle_mouse(WM_CAPTURECHANGED, 0, 0, &mut cfg, &monitors);
        assert!(!win.dragging);
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        win.close();
        assert!(!win.is_open());
    }

    #[test]
    fn sidebar_version_label_uses_pkg_version() {
        assert_eq!(
            sidebar_version_label(),
            format!("v{}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn phase2_settings_tabs_scroll_and_controls_work() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1080,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();
        assert!(cfg.wallpaper.enabled);

        win.open_tab(SettingsTab::Dock, &monitors).expect("open dock tab");
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let _ = win.render(&cfg, &monitors, &BatterySnapshot::default(), &tokens, tokens.default_accent, 0.0, 0.016).expect("render dock");
        assert!(win.max_scroll_y > 0.0);
        win.handle_mouse_wheel(-120);
        assert!(win.target_scroll_y > 0.0);

        // Dock custom button & widget toggle
        let before_btns = cfg.dock.custom_buttons.len();
        assert!(matches!(
            win.apply_btn(HitBtn::AddCustomDockButton, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.dock.custom_buttons.len(), before_btns + 1);

        // Launcher edits directly in Launchpad Edit Mode
        assert!(matches!(
            win.apply_btn(HitBtn::OpenLaunchpadEdit, &mut cfg, &monitors),
            SettingsEvent::OpenLaunchpadEdit
        ));

        // Wallpaper transitions & screensaver styles
        for tr in WallpaperTransition::all() {
            assert!(matches!(
                win.apply_btn(HitBtn::SetWallpaperTransition(tr), &mut cfg, &monitors),
                SettingsEvent::ConfigChanged
            ));
            assert_eq!(cfg.wallpaper.transition, tr);
        }
        assert!(matches!(
            win.apply_btn(HitBtn::SetWallpaperInterval(30), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.wallpaper.effective_rotate_interval_seconds(), 30);
        for st in ScreensaverStyle::all() {
            assert!(matches!(
                win.apply_btn(HitBtn::SetScreensaverStyle(st), &mut cfg, &monitors),
                SettingsEvent::ConfigChanged
            ));
            assert_eq!(cfg.screensaver.style, st);
        }

        win.close();
    }

    #[test]
    fn settings_open_and_close_spring_animations_converge() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);

        win.open(&monitors).expect("open settings");
        assert!(win.is_open());
        assert!(win.needs_render());

        let mut anim = false;
        for i in 0..80 {
            anim = win
                .render(&cfg, &monitors, &BatterySnapshot::default(), &tokens, tokens.default_accent, i as f32 * 0.016, 0.016)
                .expect("render open frame");
            if !anim {
                break;
            }
        }
        assert!(!anim, "open animation should settle");
        assert!((win.open_spring.value - 1.0).abs() < 0.01);

        win.close();
        assert!(!win.is_open());
        assert!(win.needs_render());
        for i in 0..80 {
            if !win
                .render(&cfg, &monitors, &BatterySnapshot::default(), &tokens, tokens.default_accent, i as f32 * 0.016, 0.016)
                .expect("render close frame")
            {
                break;
            }
        }
        assert!(!win.needs_render(), "close animation should hide and stop rendering");

        win.toggle(&monitors).expect("toggle open settings");
        assert!(win.is_open());
        win.toggle(&monitors).expect("toggle close settings");
        assert!(!win.is_open());
        assert!(win.is_closing);
        assert!(win.needs_render());
        win.toggle(&monitors).expect("toggle reopen while closing");
        assert!(win.is_open());
        assert!(!win.is_closing);
        win.close();
    }

    #[test]
    fn glass_opacity_toggle_and_slider_update_config() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();
        assert!(!cfg.glass.sync_all);

        assert!(matches!(
            win.apply_btn(HitBtn::ToggleGlassSyncAll, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(cfg.glass.sync_all);

        let before = SettingsWindow::glass_slider_value_from_x(100.0, 100.0, 200.0);
        assert!((before - 0.0).abs() < 1e-6);
        let end = SettingsWindow::glass_slider_value_from_x(300.0, 100.0, 200.0);
        assert!((end - 1.0).abs() < 1e-6);

        SettingsWindow::set_glass_slider(&mut cfg, GlassSliderKind::Launcher, 200.0, 100.0, 200.0);
        assert!((cfg.glass.launcher - 0.5).abs() < 1e-6);

        SettingsWindow::set_glass_slider(&mut cfg, GlassSliderKind::ContextMenu, 250.0, 100.0, 200.0);
        assert!((cfg.glass.context_menu - 0.75).abs() < 1e-6);

        // Switching theme while on a preset auto-applies that theme's recommended opacity preset
        assert!(matches!(
            win.apply_btn(HitBtn::ApplyThemeGlassPreset(1), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(matches!(
            win.apply_btn(HitBtn::SetTheme(ThemeId::OledPure), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(recommended_glass_preset(ThemeId::OledPure).matches(&cfg.glass));

        // Custom slider tweaks are preserved across theme changes
        cfg.glass.dock = 0.37;
        assert!(matches!(
            win.apply_btn(HitBtn::SetTheme(ThemeId::CrystalLight), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!((cfg.glass.dock - 0.37).abs() < 1e-6);
    }

    #[test]
    fn battery_settings_tab_renders_and_inline_nickname_edit_saves() {
        use miniglass_core::{BatterySource, DeviceBattery, DeviceType};

        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();
        let snap = BatterySnapshot {
            devices: vec![DeviceBattery::new(
                "mouse_1",
                "Superlight",
                DeviceType::Mouse,
                74,
                false,
                true,
                BatterySource::LogitechHidpp,
            )],
            engine_running: true,
            ..Default::default()
        };
        let tokens = ThemeTokens::from_preset(cfg.theme);

        win.open_tab(SettingsTab::Battery, &monitors).expect("open battery tab");
        let _ = win
            .render(&cfg, &monitors, &snap, &tokens, tokens.default_accent, 0.0, 0.016)
            .expect("render battery tab");
        assert!(win.max_scroll_y > 0.0);

        let _ = win.apply_btn(
            HitBtn::StartEditBatteryName {
                device_id: "mouse_1".into(),
                current_name: String::new(),
            },
            &mut cfg,
            &monitors,
        );
        for c in "Main Mouse".chars() {
            win.handle_char(c, &mut cfg);
        }
        assert!(matches!(
            win.handle_key(0x0D, &mut cfg),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(
            cfg.battery.get_device_display_name("mouse_1", "Superlight"),
            "Main Mouse"
        );
        win.close();
    }

    #[test]
    fn settings_window_resize_edges_and_clamping_work() {
        let edge_br = hit_test_resize_edge(905.0, 685.0, 920.0, 700.0).expect("bottom-right corner");
        assert!(edge_br.right && edge_br.bottom && !edge_br.left && !edge_br.top);
        assert_eq!(edge_br.cursor_code(), 3);

        let edge_left = hit_test_resize_edge(8.0, 300.0, 920.0, 700.0).expect("left edge");
        assert!(edge_left.left && !edge_left.right && !edge_left.top && !edge_left.bottom);
        assert_eq!(edge_left.cursor_code(), 1);

        assert!(hit_test_resize_edge(400.0, 300.0, 920.0, 700.0).is_none());

        let resized = compute_resized_rect(
            ResizeEdge {
                left: true,
                right: false,
                top: true,
                bottom: false,
            },
            [200, 150, 920, 700],
            [-100, -50],
            [760, 520],
            [1400, 1000],
        );
        assert_eq!(resized, [100, 100, 1020, 750]);

        // Shrinking past minimum clamps width/height and anchors opposite edge
        let shrunk = compute_resized_rect(
            ResizeEdge {
                left: true,
                right: false,
                top: false,
                bottom: true,
            },
            [200, 150, 920, 700],
            [500, -500],
            [760, 520],
            [1400, 1000],
        );
        assert_eq!(shrunk, [200 + 920 - 760, 150, 760, 520]);

        // Modules tab renders cleanly with Language, Profiles & Backup, and Battery Saver Automation
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);
        win.open_tab(SettingsTab::Modules, &monitors).expect("open modules");
        let _ = win
            .render(&cfg, &monitors, &BatterySnapshot::default(), &tokens, tokens.default_accent, 0.0, 0.016)
            .expect("render modules");
        assert!(win.max_scroll_y > 0.0, "Modules tab should scroll cleanly with language, profiles, and automation");
        win.close();
    }

    #[test]
    fn context_menu_settings_tab_toggles_categories_and_renders() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);

        win.open_tab(SettingsTab::ContextMenu, &monitors).expect("open context menu tab");
        let _ = win
            .render(&cfg, &monitors, &BatterySnapshot::default(), &tokens, tokens.default_accent, 0.0, 0.016)
            .expect("render context menu tab");
        assert!(!win.hits.is_empty());

        assert!(matches!(
            win.apply_btn(HitBtn::ToggleContextMenuArchive, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.context_menu.show_archive_section);

        assert!(matches!(
            win.apply_btn(HitBtn::ToggleContextMenuWindow, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.context_menu.show_window_section);

        win.close();
    }

    #[test]
    fn settings_search_filters_across_all_tabs_and_new_controls() {
        assert!(filter_search_entries("").is_empty());
        assert!(filter_search_entries("   ").is_empty());
        assert!(filter_search_entries("zzzz_nonexistent_setting_xyz").is_empty());

        let queries = [
            ("language", SettingsTab::Modules),
            ("profiles", SettingsTab::Modules),
            ("toml", SettingsTab::Modules),
            ("battery saver", SettingsTab::Modules),
            ("custom user themes", SettingsTab::Themes),
            ("theme schedule", SettingsTab::Themes),
            ("window previews", SettingsTab::Dock),
            ("notifications", SettingsTab::Dock),
            ("frecency", SettingsTab::Launcher),
            ("clipboard", SettingsTab::Launcher),
            ("currency", SettingsTab::Launcher),
            ("snap", SettingsTab::Widgets),
            ("right-click", SettingsTab::ContextMenu),
            ("peripherals", SettingsTab::Battery),
            ("screensaver", SettingsTab::WallpaperOled),
            ("updates", SettingsTab::Updates),
        ];
        for (q, expected_tab) in queries {
            let matches = filter_search_entries(q);
            assert!(
                matches.iter().any(|e| e.tab == expected_tab),
                "query '{q}' should match tab {expected_tab:?}, got {matches:?}"
            );
        }
    }

    #[test]
    fn settings_keyboard_navigation_ctrl_f_arrows_enter_tab_and_esc() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();

        win.open(&monitors).expect("open settings");
        assert_eq!(win.current_tab(), SettingsTab::Modules);

        // Tab and Shift+Tab cycle tabs
        win.handle_key_with_modifiers(0x09, false, false, &mut cfg);
        assert_eq!(win.current_tab(), SettingsTab::Themes);
        win.handle_key_with_modifiers(0x09, false, false, &mut cfg);
        assert_eq!(win.current_tab(), SettingsTab::Dock);
        win.handle_key_with_modifiers(0x09, true, false, &mut cfg);
        assert_eq!(win.current_tab(), SettingsTab::Themes);

        // Up/Down cycle tabs when search query is empty
        win.handle_key_with_modifiers(0x28, false, false, &mut cfg);
        assert_eq!(win.current_tab(), SettingsTab::Dock);
        win.handle_key_with_modifiers(0x26, false, false, &mut cfg);
        assert_eq!(win.current_tab(), SettingsTab::Themes);

        // Ctrl+F focuses search bar
        win.handle_key_with_modifiers(0x46, false, true, &mut cfg);
        assert!(win.is_search_focused());

        // Typing into search bar + Backspace deletes last char
        for ch in "clipboarx".chars() {
            win.handle_char(ch, &mut cfg);
        }
        assert_eq!(win.search_query(), "clipboarx");
        win.handle_key_with_modifiers(0x08, false, false, &mut cfg);
        assert_eq!(win.search_query(), "clipboar");
        win.handle_char('d', &mut cfg);
        assert_eq!(win.search_query(), "clipboard");

        // Enter jumps directly to the matched tab and clears search focus
        win.handle_key_with_modifiers(0x0D, false, false, &mut cfg);
        assert_eq!(win.current_tab(), SettingsTab::Launcher);
        assert!(!win.is_search_focused());
        assert!(win.search_query().is_empty());

        // Multi-result search: Up/Down moves selection through filtered results
        win.handle_key_with_modifiers(0x46, false, true, &mut cfg);
        for ch in "theme".chars() {
            win.handle_char(ch, &mut cfg);
        }
        let multi = filter_search_entries(win.search_query());
        assert!(multi.len() >= 2, "expected multiple results for 'theme'");
        assert_eq!(win.search_selected(), 0);
        win.handle_key_with_modifiers(0x28, false, false, &mut cfg);
        assert_eq!(win.search_selected(), 1);
        win.handle_key_with_modifiers(0x26, false, false, &mut cfg);
        assert_eq!(win.search_selected(), 0);

        // First Esc clears non-empty search text without closing Settings
        win.handle_key_with_modifiers(0x1B, false, false, &mut cfg);
        assert!(win.is_open());
        assert!(win.search_query().is_empty());
        assert!(!win.is_search_focused());

        // Second Esc closes Settings
        win.handle_key_with_modifiers(0x1B, false, false, &mut cfg);
        assert!(!win.is_open());
    }

    #[test]
    fn settings_per_tab_reset_and_new_controls_update_config() {
        use miniglass_core::{Language, ThemeScheduleMode};

        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);

        // Language & Battery Saver Automation
        assert!(matches!(
            win.apply_btn(HitBtn::SetLanguage(Language::Ja), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.language, Language::Ja);
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleAutoBatterySaver, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(cfg.automation.battery_saver_enabled);
        assert!(matches!(
            win.apply_btn(HitBtn::CycleAutoBatteryTheme, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.automation.battery_target_theme, Some(ThemeId::LiquidGlass));

        // Custom user theme selection and built-in fallback clearing active_custom_theme
        assert!(matches!(
            win.apply_btn(HitBtn::SelectCustomTheme("aurora_violet".into()), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.active_custom_theme.as_deref(), Some("aurora_violet"));
        assert!(matches!(
            win.apply_btn(HitBtn::SetTheme(ThemeId::OledPure), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.active_custom_theme, None);
        assert_eq!(cfg.theme, ThemeId::OledPure);

        // Theme schedule automation
        assert!(matches!(
            win.apply_btn(HitBtn::SetThemeScheduleMode(ThemeScheduleMode::TimeOfDay), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.automation.theme_schedule_mode, ThemeScheduleMode::TimeOfDay);
        let prev_day = cfg.automation.day_start_hour;
        assert!(matches!(
            win.apply_btn(HitBtn::AdjustScheduleDayHour(1), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.automation.day_start_hour, (prev_day + 1) % 24);

        // New Dock toggles & Notifications widget
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleDockWindowPreviews, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.dock.show_window_previews);
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleDockDragDrop, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.dock.enable_drag_drop);
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleDockAttentionBadges, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.dock.show_attention_badges);
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleDockProgressIndicators, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.dock.show_progress_indicators);
        assert!(matches!(
            win.apply_btn(
                HitBtn::ToggleDockWidget {
                    widget_id: DockWidgetKind::Notifications.default_id().into(),
                    kind: DockWidgetKind::Notifications,
                },
                &mut cfg,
                &monitors
            ),
            SettingsEvent::ConfigChanged
        ));
        assert!(cfg
            .dock
            .default_monitor
            .widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::Notifications && w.visible));

        // New Launcher toggles
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleLauncherFrecency, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.launcher.enable_frecency);
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleLauncherPersistClipboard, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(cfg.launcher.persist_clipboard_history);
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleLauncherCurrencyConverter, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.launcher.enable_currency_converter);

        // Per-tab reset on Dock resets ONLY cfg.dock while preserving Launcher & Language
        win.open_tab(SettingsTab::Dock, &monitors).expect("open dock");
        assert!(matches!(
            win.apply_btn(HitBtn::ResetCurrentTab, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(cfg.dock.show_window_previews);
        assert!(cfg.dock.enable_drag_drop);
        assert!(!cfg.launcher.enable_frecency, "Dock reset must not reset Launcher");
        assert_eq!(cfg.language, Language::Ja, "Dock reset must not reset Language");

        // Render all updated tabs with search dropdown open to verify layout & drawing
        for tab in [
            SettingsTab::Modules,
            SettingsTab::Themes,
            SettingsTab::Dock,
            SettingsTab::Launcher,
        ] {
            win.open_tab(tab, &monitors).expect("open tab");
            let _ = win
                .render(
                    &cfg,
                    &monitors,
                    &BatterySnapshot::default(),
                    &tokens,
                    tokens.default_accent,
                    0.0,
                    0.016,
                )
                .expect("render tab");
            assert!(!win.hits.is_empty());
        }
        win.handle_key_with_modifiers(0x46, false, true, &mut cfg);
        for ch in "theme".chars() {
            win.handle_char(ch, &mut cfg);
        }
        let _ = win
            .render(
                &cfg,
                &monitors,
                &BatterySnapshot::default(),
                &tokens,
                tokens.default_accent,
                0.0,
                0.016,
            )
            .expect("render with search dropdown");
        win.close();
    }

    #[test]
    fn v2_settings_controls_update_config_and_render_cleanly() {
        let device = RenderDevice::new().expect("gpu render device");
        let mut win = SettingsWindow::new(device);
        let monitors = vec![MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1032,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);

        // Live refraction, audio visualizer, tiling, focus, live shader, welcome wizard
        assert!(matches!(
            win.apply_btn(HitBtn::ToggleLiveRefraction, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(cfg.live_refraction_enabled);

        assert!(matches!(
            win.apply_btn(HitBtn::ToggleAudioVisualizer, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.enable_audio_visualizer);

        assert!(matches!(
            win.apply_btn(
                HitBtn::SetTilingLayout(miniglass_core::tiling::TilingLayout::Thirds),
                &mut cfg,
                &monitors
            ),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(
            cfg.tiling.default_layout,
            miniglass_core::tiling::TilingLayout::Thirds
        );

        assert!(matches!(
            win.apply_btn(HitBtn::AdjustTilingGap(4), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.tiling.gap_px, 12);

        assert!(matches!(
            win.apply_btn(HitBtn::AdjustFocusWorkMin(5), &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(cfg.focus.work_minutes, 30);

        assert!(matches!(
            win.apply_btn(
                HitBtn::SetWallpaperLiveShader(
                    miniglass_core::config::LiveShaderKind::LiquidCaustics
                ),
                &mut cfg,
                &monitors
            ),
            SettingsEvent::ConfigChanged
        ));
        assert_eq!(
            cfg.wallpaper.live_shader,
            miniglass_core::config::LiveShaderKind::LiquidCaustics
        );

        assert!(matches!(
            win.apply_btn(HitBtn::OpenOnboardingWizard, &mut cfg, &monitors),
            SettingsEvent::ConfigChanged
        ));
        assert!(!cfg.onboarding_completed);
        assert!(win.take_open_onboarding_request());
        assert!(!win.take_open_onboarding_request());

        // Diagnostics setter + search catalog coverage
        win.set_diagnostics(DiagnosticsSnapshot::capture(60.0, true, true, 1));
        assert!(!filter_search_entries("diagnostics").is_empty());
        assert!(!filter_search_entries("theme editor").is_empty());
        assert!(!filter_search_entries("tiling").is_empty());
        assert!(!filter_search_entries("live shader").is_empty());

        for tab in [
            SettingsTab::Modules,
            SettingsTab::Themes,
            SettingsTab::Dock,
            SettingsTab::Launcher,
            SettingsTab::WallpaperOled,
            SettingsTab::Updates,
        ] {
            win.open_tab(tab, &monitors).expect("open tab");
            let _ = win
                .render(
                    &cfg,
                    &monitors,
                    &BatterySnapshot::default(),
                    &tokens,
                    tokens.default_accent,
                    0.0,
                    0.016,
                )
                .expect("render tab");
            assert!(!win.hits.is_empty());
        }
        win.close();
    }
}
