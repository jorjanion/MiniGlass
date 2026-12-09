use anyhow::Result;
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use windows::core::w;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, LoadCursorW, SetCursor, SetForegroundWindow, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_SETCURSOR,
};

use miniglass_core::config::{LauncherHotkeyMode, ScreensaverStyle, WallpaperPackMode};
use miniglass_core::{
    autostart::{is_autostart_enabled, set_autostart},
    cursor_monitor, glass_presets_for_theme, import_windows_pinned_taskbar_apps,
    recommended_glass_preset, AccentMode, BatterySnapshot, CustomDockButton, DockMonitorConfig,
    DockPosition, DockVisibilityMode, DockWidgetConfig, DockWidgetKind, DockZone,
    GlassOpacityConfig, MiniGlassConfig, MonitorInfo, ThemeId, ThemeTokens, WallpaperTransition,
    WidgetInstanceConfig, WidgetKind,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, battery_status_color, d2d_color, draw_battery_meter, draw_brand_mark,
    draw_checkbox_icon,
    draw_close_icon, draw_glass_pill, draw_hairline_h, draw_hairline_v, draw_music_icon,
    draw_peripheral_icon, draw_search_icon, draw_telemetry_icon, draw_text, draw_text_centered,
    draw_timer_icon, draw_toggle_switch_animated, draw_widget_icon, hairline_color, surface_fill,
    CompositionSurface, GlassUniforms, RenderDevice, SharedBackdrop, SpringValue, UiTokens,
    WindowPlacement,
};
use miniglass_widgets::{centered_widget_origin_dip, next_unique_widget_id};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlassSliderKind {
    Master,
    Dock,
    Widgets,
    Launcher,
    Popups,
    ContextMenu,
    Settings,
}

#[derive(Debug, Clone)]
enum HitBtn {
    Close,
    Tab(SettingsTab),
    ToggleTaskbarHide,
    ToggleDock,
    ToggleLauncher,
    ToggleWidgets,
    ToggleWallpaper,
    ToggleScreensaver,
    ToggleBatteryModule,
    ToggleDesktopContextMenu,
    CycleContextMenuScope,
    ToggleContextMenuOpen,
    ToggleContextMenuClipboard,
    ToggleContextMenuArchive,
    ToggleContextMenuManage,
    ToggleContextMenuWindow,
    ToggleContextMenuTools,
    ToggleContextMenuMiniGlass,
    ToggleContextMenuClassicFallback,
    ToggleAutostart,
    ToggleUpdater,
    RestoreTaskbarNow,
    RestoreAllDefaults,
    QuitApp,
    SetTheme(ThemeId),
    ApplyThemeGlassPreset(usize),
    SetAccentMode(AccentMode),
    SetManualAccent(String),
    ToggleGlassSyncAll,
    GlassSlider {
        kind: GlassSliderKind,
        track_x: f32,
        track_w: f32,
    },
    SelectAllMonitors,
    SelectMonitor(usize),
    CycleDockPos,
    CycleDockVisibility,
    ToggleDockAutoHideDesktop,
    ToggleMonitorDock,
    ToggleDockClock24h,
    ToggleDockClockSeconds,
    ToggleDockLyrics,
    ToggleWeatherFahrenheit,
    ImportPinnedApps,
    MovePinnedApp { index: usize, delta: isize },
    RemovePinnedApp { index: usize },
    ToggleDockWidget { widget_id: String, kind: DockWidgetKind },
    MoveDockWidget { widget_id: String, delta: isize },
    CycleDockWidgetZone { widget_id: String },
    RemoveCustomDockButton { id: String },
    AddCustomDockButton,
    CycleHotkeyMode,
    ToggleCursorMonitor,
    CycleLaunchpadColumns,
    OpenLaunchpadEdit,
    ToggleWidgetEdit,
    ToggleWidgetSnap,
    CycleGridSize,
    AddWidget(WidgetKind),
    ToggleDesktopWidgetVisible { id: String },
    RemoveDesktopWidget { id: String },
    SetWallpaperPackMode(WallpaperPackMode),
    PickWallpaperFolder,
    PrevWallpaper,
    NextWallpaper,
    SelectWallpaper(usize),
    ToggleWallpaperVeto(PathBuf),
    SetWallpaperTransition(WallpaperTransition),
    SetWallpaperInterval(u32),
    SetWallpaperTransitionDuration(u32),
    ToggleWallpaperOnlineSync,
    SyncOnlineWallpaperPack,
    SetScreensaverStyle(ScreensaverStyle),
    ToggleScreensaverShowDate,
    ToggleScreensaverSecondsArc,
    PreviewScreensaver,
    TogglePixelShift,
    CycleSaverTimeout,
    CycleSaverBrightness,
    ToggleDeferFullscreen,
    CheckUpdatesNow,
    ToggleBatteryHideWhenEmpty,
    ToggleBatteryShowPct,
    ToggleBatteryAutoCompact,
    CycleBatteryPollInterval,
    RefreshBatteryNow,
    ExportBatteryDiagnostics,
    AdjustBatteryLowThreshold(i8),
    AdjustBatteryCriticalThreshold(i8),
    ToggleBatteryVisualAlert,
    ToggleBatteryAudioAlert,
    ToggleBatteryFullChargeAlert,
    ToggleBatteryDeferFullscreen,
    StartEditBatteryName {
        device_id: String,
        current_name: String,
    },
    ClearBatteryCustomName {
        device_id: String,
    },
    MoveBatteryDevice {
        device_id: String,
        delta: isize,
    },
    ToggleBatteryDeviceHidden {
        device_id: String,
    },
    ToggleBatteryDeviceMute {
        device_id: String,
    },
    CycleBatteryDeviceLow {
        device_id: String,
    },
    CycleBatteryDeviceCritical {
        device_id: String,
    },
}

const DEFAULT_WIN_W_DIP: f32 = 920.0;
const DEFAULT_WIN_H_DIP: f32 = 700.0;
const MIN_WIN_W_DIP: f32 = 760.0;
const MIN_WIN_H_DIP: f32 = 520.0;
const RESIZE_BORDER_DIP: f32 = 8.0;
const RESIZE_CORNER_DIP: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResizeEdge {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl ResizeEdge {
    fn cursor_code(self) -> u8 {
        match (self.left, self.right, self.top, self.bottom) {
            (true, false, true, false) | (false, true, false, true) => 3, // NWSE
            (false, true, true, false) | (true, false, false, true) => 4, // NESW
            (true, false, false, false) | (false, true, false, false) => 1, // WE
            (false, false, true, false) | (false, false, false, true) => 2, // NS
            _ => 0,
        }
    }
}

fn cursor_resource_for_code(code: u8) -> Option<windows::core::PCWSTR> {
    match code {
        1 => Some(IDC_SIZEWE),
        2 => Some(IDC_SIZENS),
        3 => Some(IDC_SIZENWSE),
        4 => Some(IDC_SIZENESW),
        _ => None,
    }
}

fn hit_test_resize_edge(dip_x: f32, dip_y: f32, dip_w: f32, dip_h: f32) -> Option<ResizeEdge> {
    if dip_x < 0.0 || dip_y < 0.0 || dip_x > dip_w || dip_y > dip_h {
        return None;
    }
    let pad = UiTokens::SHADOW_PAD;
    if dip_x >= dip_w - pad - RESIZE_CORNER_DIP && dip_y >= dip_h - pad - RESIZE_CORNER_DIP {
        return Some(ResizeEdge {
            left: false,
            right: true,
            top: false,
            bottom: true,
        });
    }
    let left = dip_x <= pad + RESIZE_BORDER_DIP;
    let right = dip_x >= dip_w - pad - RESIZE_BORDER_DIP;
    let top = dip_y <= pad + RESIZE_BORDER_DIP;
    let bottom = dip_y >= dip_h - pad - RESIZE_BORDER_DIP;
    if left || right || top || bottom {
        Some(ResizeEdge {
            left,
            right,
            top,
            bottom,
        })
    } else {
        None
    }
}

fn clamp_settings_size_dip(
    w_dip: f32,
    h_dip: f32,
    mon: Option<&MonitorInfo>,
    scale: f32,
) -> [f32; 2] {
    let s = scale.max(0.5);
    let (max_w, max_h) = if let Some(m) = mon {
        (
            (m.work_width as f32 / s - 24.0).max(480.0),
            (m.work_height as f32 / s - 24.0).max(420.0),
        )
    } else {
        (1600.0, 1200.0)
    };
    let min_w = MIN_WIN_W_DIP.min(max_w);
    let min_h = MIN_WIN_H_DIP.min(max_h);
    [w_dip.clamp(min_w, max_w), h_dip.clamp(min_h, max_h)]
}

fn compute_resized_rect(
    edge: ResizeEdge,
    start_rect: [i32; 4],
    delta: [i32; 2],
    min_px: [i32; 2],
    max_px: [i32; 2],
) -> [i32; 4] {
    let [dx, dy] = delta;
    let [min_w_px, min_h_px] = min_px;
    let [max_w_px, max_h_px] = max_px;
    let mut left = start_rect[0];
    let mut top = start_rect[1];
    let mut right = start_rect[0] + start_rect[2];
    let mut bottom = start_rect[1] + start_rect[3];

    if edge.left {
        let next_left = left + dx;
        let max_left = right - min_w_px;
        let min_left = right - max_w_px;
        left = next_left.clamp(min_left, max_left);
    }
    if edge.right {
        let next_right = right + dx;
        let min_right = left + min_w_px;
        let max_right = left + max_w_px;
        right = next_right.clamp(min_right, max_right);
    }
    if edge.top {
        let next_top = top + dy;
        let max_top = bottom - min_h_px;
        let min_top = bottom - max_h_px;
        top = next_top.clamp(min_top, max_top);
    }
    if edge.bottom {
        let next_bottom = bottom + dy;
        let min_bottom = top + min_h_px;
        let max_bottom = top + max_h_px;
        bottom = next_bottom.clamp(min_bottom, max_bottom);
    }

    [left, top, right - left, bottom - top]
}

struct HitZone {
    rect: [f32; 4],
    btn: HitBtn,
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
    editing_battery_device_id: Option<String>,
    editing_battery_name_buf: String,
    wallpaper_paths: Vec<PathBuf>,
    current_wallpaper_path: Option<PathBuf>,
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
            editing_battery_device_id: None,
            editing_battery_name_buf: String::new(),
            wallpaper_paths: Vec::new(),
            current_wallpaper_path: None,
            dirty: true,
            was_animating: false,
            last_hovered_hit: None,
            last_grip_hot: false,
            last_render_sig: 0,
            status_banner: String::new(),
        }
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
        std::mem::discriminant(&cfg.theme).hash(&mut hasher);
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
        cfg.dock.pinned_apps.len().hash(&mut hasher);
        let hash_mon = |h: &mut DefaultHasher, m: &DockMonitorConfig| {
            m.enabled.hash(h);
            std::mem::discriminant(&m.position).hash(h);
            std::mem::discriminant(&m.visibility).hash(h);
            m.auto_hide_show_on_desktop.hash(h);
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
        self.autostart_enabled = self.autostart_shared.load(Ordering::Relaxed);
        if !self.autostart_query_started.swap(true, Ordering::AcqRel) {
            let shared = self.autostart_shared.clone();
            std::thread::spawn(move || {
                shared.store(is_autostart_enabled(), Ordering::Relaxed);
            });
        }
        Ok(())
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
        if self.tab != tab {
            self.tab = tab;
            self.active_slider = None;
            self.editing_battery_device_id = None;
            self.editing_battery_name_buf.clear();
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.max_scroll_y = 0.0;
            self.dirty = true;
            self.last_hovered_hit = None;
        }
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
        self.dirty = false;
        self.was_animating = false;
        self.open_spring.snap(0.0);
        if let Some(s) = &mut self.surface {
            s.clear_live_drag_backdrop();
            s.hide();
        }
    }

    pub fn handle_char(&mut self, ch: char, cfg: &mut MiniGlassConfig) -> SettingsEvent {
        if !self.is_open || self.is_closing || self.editing_battery_device_id.is_none() {
            return SettingsEvent::None;
        }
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
        SettingsEvent::None
    }

    pub fn handle_key(&mut self, vk: u16, cfg: &mut MiniGlassConfig) -> SettingsEvent {
        if !self.is_open || self.is_closing {
            return SettingsEvent::None;
        }
        if self.editing_battery_device_id.is_some() {
            match vk {
                0x0D => return self.commit_battery_name_edit(cfg), // VK_RETURN
                0x1B => {
                    // VK_ESCAPE
                    self.editing_battery_device_id = None;
                    self.editing_battery_name_buf.clear();
                    return SettingsEvent::None;
                }
                _ => {}
            }
        } else if vk == 0x1B {
            self.close();
        }
        SettingsEvent::None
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
                    return self.apply_btn(h.btn.clone(), cfg, monitors);
                }
            }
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
                if self.tab != t {
                    self.tab = t;
                    self.active_slider = None;
                    self.editing_battery_device_id = None;
                    self.editing_battery_name_buf.clear();
                    self.scroll_y = 0.0;
                    self.target_scroll_y = 0.0;
                    self.max_scroll_y = 0.0;
                    self.dirty = true;
                    self.last_hovered_hit = None;
                }
                SettingsEvent::None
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
                if was_using_preset {
                    cfg.glass = recommended_glass_preset(t).to_glass_config();
                }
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
                        .unwrap_or_else(|| mcfg.legacy_flag_visible(kind))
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
        };
        let toggle_anim = &mut self.toggle_anim;
        let hits = &mut self.hits;
        hits.clear();
        let mut next_max_scroll = 0.0f32;

        surf.render_frame(&[glass], |ctx, dip_w, dip_h| {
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

struct SettingsViewState<'a> {
    tab: SettingsTab,
    sel_mon: Option<usize>,
    banner: &'a str,
    autostart: bool,
    cursor_dip: Option<[f32; 2]>,
    scroll_y: f32,
    highlighted_pinned_idx: Option<usize>,
    highlighted_dock_widget_id: Option<&'a str>,
    highlighted_desktop_widget_id: Option<&'a str>,
    editing_battery_device_id: Option<&'a str>,
    editing_battery_name_buf: &'a str,
    wallpaper_paths: &'a [PathBuf],
    current_wallpaper_path: Option<&'a Path>,
}

fn format_wallpaper_label(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Wallpaper");
    let trimmed = stem.strip_prefix("online_").unwrap_or(stem);
    let after_digits = trimmed
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start_matches('_');
    let base = if after_digits.is_empty() {
        trimmed
    } else {
        after_digits
    };
    base.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn active_dock_monitor_cfg(
    cfg: &MiniGlassConfig,
    monitors: &[MonitorInfo],
    sel_mon: Option<usize>,
) -> DockMonitorConfig {
    if let Some(idx) = sel_mon {
        if let Some(m) = monitors.get(idx) {
            return cfg.dock.config_for_monitor(&m.id);
        }
    }
    cfg.dock.default_monitor.clone()
}

fn mutate_dock_monitor_cfg<F: FnMut(&mut DockMonitorConfig, &[CustomDockButton])>(
    cfg: &mut MiniGlassConfig,
    monitors: &[MonitorInfo],
    sel_mon: Option<usize>,
    mut f: F,
) {
    let custom = &cfg.dock.custom_buttons;
    if let Some(idx) = sel_mon {
        if let Some(m) = monitors.get(idx) {
            let entry = cfg
                .dock
                .per_monitor
                .entry(m.id.clone())
                .or_insert_with(|| cfg.dock.default_monitor.clone());
            f(entry, custom);
            return;
        }
    }
    f(&mut cfg.dock.default_monitor, custom);
    for entry in cfg.dock.per_monitor.values_mut() {
        f(entry, custom);
    }
}

fn sync_custom_buttons_into_monitor(mcfg: &mut DockMonitorConfig, custom_buttons: &[CustomDockButton]) {
    mcfg.ensure_widgets_initialized();
    for btn in custom_buttons {
        if !mcfg.widgets.iter().any(|w| w.id == btn.id) {
            mcfg.widgets.push(DockWidgetConfig {
                id: btn.id.clone(),
                kind: DockWidgetKind::CustomButton,
                zone: btn.zone,
                visible: btn.visible,
                label: btn.label.clone(),
                command: btn.command.clone(),
                args: btn.args.clone(),
                icon_path: btn.icon_path.clone(),
            });
        }
    }
}

fn next_dock_position(pos: DockPosition) -> DockPosition {
    match pos {
        DockPosition::Bottom => DockPosition::Left,
        DockPosition::Left => DockPosition::Top,
        DockPosition::Top => DockPosition::Right,
        DockPosition::Right => DockPosition::Bottom,
    }
}

fn next_dock_visibility(vis: DockVisibilityMode) -> DockVisibilityMode {
    match vis {
        DockVisibilityMode::AlwaysOnTop => DockVisibilityMode::ReserveWorkArea,
        DockVisibilityMode::ReserveWorkArea => DockVisibilityMode::AutoHide,
        DockVisibilityMode::AutoHide => DockVisibilityMode::AlwaysOnTop,
    }
}

fn consensus_position(cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Option<DockPosition> {
    let first = monitors.first().map(|m| cfg.dock.config_for_monitor(&m.id).position)?;
    if monitors
        .iter()
        .all(|m| cfg.dock.config_for_monitor(&m.id).position == first)
    {
        Some(first)
    } else {
        None
    }
}

fn consensus_visibility(cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Option<DockVisibilityMode> {
    let first = monitors
        .first()
        .map(|m| cfg.dock.config_for_monitor(&m.id).visibility)?;
    if monitors
        .iter()
        .all(|m| cfg.dock.config_for_monitor(&m.id).visibility == first)
    {
        Some(first)
    } else {
        None
    }
}

fn pt_in(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

fn step_toggle(
    map: &mut HashMap<&'static str, f32>,
    key: &'static str,
    on: bool,
    dt: f32,
    any_anim: &mut bool,
) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    if dt <= 0.0 {
        map.insert(key, target);
        return target;
    }
    let val = map.entry(key).or_insert(target);
    if (*val - target).abs() > 0.005 {
        let rate = 1.0 - (-18.0 * dt.clamp(0.001, 0.05)).exp();
        *val += (target - *val) * rate;
        if (*val - target).abs() <= 0.005 {
            *val = target;
        } else {
            *any_anim = true;
        }
    } else {
        *val = target;
    }
    *val
}

fn make_settings_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    opacity: f32,
    sw: f32,
    sh: f32,
    scale: f32,
    time_sec: f32,
) -> GlassUniforms {
    let pad = UiTokens::SHADOW_PAD * scale;
    let mut uni = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
        22.0 * scale,
        time_sec,
        0.10,
        [sw * 0.3, sh * 0.2],
    );
    apply_surface_opacity(&mut uni, tokens, opacity);
    uni
}

#[allow(clippy::too_many_arguments)]
fn draw_glass_opacity_slider_row(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    hits: &mut Vec<HitZone>,
    row_rect: [f32; 4],
    label: &str,
    value: f32,
    kind: GlassSliderKind,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    cursor_dip: Option<[f32; 2]>,
    vp_top: f32,
    vp_bottom: f32,
) {
    let [rx, ry, rw, _rh] = row_rect;
    let clamped = value.clamp(0.0, 1.0);
    let pct = (clamped * 100.0).round() as u32;
    draw_text(
        ctx,
        dwrite,
        label,
        [rx + 16.0, ry + 8.0, rw - 92.0, 18.0],
        12.4,
        600,
        tokens.text_primary,
        false,
        false,
    );
    let pct_str = format!("{pct}%");
    draw_text(
        ctx,
        dwrite,
        &pct_str,
        [rx + rw - 72.0, ry + 8.0, 56.0, 18.0],
        12.0,
        600,
        accent,
        true,
        false,
    );

    let track_x = rx + 16.0;
    let track_w = (rw - 32.0).max(40.0);
    let track_y = ry + 33.0;
    let track_h = 6.0;
    let t = clamped.clamp(0.0, 1.0);

    draw_glass_pill(
        ctx,
        [track_x, track_y, track_w, track_h],
        3.0,
        surface_fill(tokens, 0.14),
        hairline_color(tokens, 0.12),
        0.5,
    );
    let fill_w = (track_w * t).max(track_h);
    draw_glass_pill(
        ctx,
        [track_x, track_y, fill_w, track_h],
        3.0,
        accent,
        [0.0; 4],
        0.0,
    );

    let hit_r = [track_x - 4.0, track_y - 10.0, track_w + 8.0, 26.0];
    let hov = pt_in(cursor_dip, hit_r);
    let knob = if hov { 15.0 } else { 13.0 };
    let kx = (track_x + track_w * t - knob * 0.5).clamp(track_x, track_x + track_w - knob);
    let ky = track_y + (track_h - knob) * 0.5;
    draw_glass_pill(
        ctx,
        [kx, ky, knob, knob],
        knob * 0.5,
        [0.98, 0.99, 1.0, 0.98],
        hairline_color(tokens, 0.30),
        0.9,
    );

    push_clipped_hit(
        hits,
        hit_r,
        HitBtn::GlassSlider {
            kind,
            track_x,
            track_w,
        },
        vp_top,
        vp_bottom,
    );
}

fn sidebar_version_label() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

fn draw_section_label(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    color: [f32; 4],
) {
    draw_text(ctx, dwrite, text, [x + 2.0, y, w - 4.0, 18.0], 11.5, 600, color, false, false);
}

#[allow(clippy::too_many_arguments)]
fn draw_value_pill(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    row: [f32; 4],
    label: &str,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    accented: bool,
) {
    let min_w = (label.len() as f32 * 7.4 + 26.0).clamp(76.0, 244.0);
    let ph = 26.0;
    let pr = [row[0] + row[2] - min_w - 14.0, row[1] + (row[3] - ph) * 0.5, min_w, ph];
    let fill = if accented {
        [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }]
    } else {
        surface_fill(tokens, 0.08)
    };
    let border = if accented {
        [accent[0], accent[1], accent[2], 0.36]
    } else {
        hairline_color(tokens, 0.14)
    };
    let text_col = if accented && tokens.dark {
        [
            (accent[0] * 0.55 + 0.45).min(1.0),
            (accent[1] * 0.55 + 0.45).min(1.0),
            (accent[2] * 0.55 + 0.45).min(1.0),
            0.96,
        ]
    } else if accented {
        accent
    } else {
        tokens.text_primary
    };
    draw_glass_pill(ctx, pr, 8.0, fill, border, 0.8);
    draw_text_centered(ctx, dwrite, label, pr, 11.8, 600, text_col);
}

fn create_round_stroke(d2d_factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle1> {
    unsafe {
        d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok()
    }
}

fn draw_tab_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    tab: SettingsTab,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]);
    match tab {
        SettingsTab::Modules => {
            // Two minimalist toggle tracks
            let tw = s * 0.72;
            let th = s * 0.28;
            let x0 = cx - tw * 0.5;
            draw_glass_pill(ctx, [x0, cy - th - 1.5, tw, th], th * 0.5, [0.0; 4], color, 1.3);
            draw_glass_pill(ctx, [x0 + tw - th + 1.0, cy - th - 0.5, th - 2.0, th - 2.0], (th - 2.0) * 0.5, color, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [x0, cy + 1.5, tw, th], th * 0.5, [0.0; 4], color, 1.3);
            draw_glass_pill(ctx, [x0 + 1.0, cy + 2.5, th - 2.0, th - 2.0], (th - 2.0) * 0.5, color, [0.0; 4], 0.0);
        }
        SettingsTab::Themes => {
            // Overlapping glass circles
            let r = s * 0.25;
            unsafe {
                if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx - r * 0.48, y: cy + r * 0.25 },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.4,
                        None,
                    );
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx + r * 0.48, y: cy - r * 0.25 },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.4,
                        None,
                    );
                }
            }
        }
        SettingsTab::Dock => {
            draw_monitor_icon(ctx, rect, false, color);
        }
        SettingsTab::Launcher => {
            draw_search_icon(ctx, d2d_factory, [rect[0] - 1.0, rect[1] - 1.0, rect[2] + 2.0, rect[3] + 2.0], color);
        }
        SettingsTab::Widgets => {
            draw_widget_icon(ctx, [rect[0] - 2.0, rect[1] - 2.0, rect[2] + 4.0, rect[3] + 4.0], color);
        }
        SettingsTab::ContextMenu => {
            let mw = s * 0.72;
            let mh = s * 0.80;
            let x0 = cx - mw * 0.5;
            let y0 = cy - mh * 0.5;
            draw_glass_pill(ctx, [x0, y0, mw, mh], 2.8, [0.0; 4], color, 1.3);
            for i in 0..3 {
                let ly = y0 + mh * (0.28 + i as f32 * 0.22);
                draw_glass_pill(
                    ctx,
                    [x0 + 2.6, ly, mw - 5.2, 1.6],
                    0.8,
                    color,
                    [0.0; 4],
                    0.0,
                );
            }
        }
        SettingsTab::Battery => {
            let bw = s * 0.72;
            let bh = s * 0.48;
            let bx = cx - bw * 0.5 - 1.0;
            let by = cy - bh * 0.5;
            draw_glass_pill(ctx, [bx, by, bw, bh], 2.5, [0.0; 4], color, 1.35);
            draw_glass_pill(ctx, [bx + bw + 1.0, cy - bh * 0.24, 2.0, bh * 0.48], 0.9, color, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx + 2.4, by + 2.4, (bw - 4.8) * 0.65, bh - 4.8], 1.2, color, [0.0; 4], 0.0);
        }
        SettingsTab::WallpaperOled => {
            // Framed horizon / OLED glow
            let w = s * 0.76;
            let h = s * 0.58;
            let x0 = cx - w * 0.5;
            let y0 = cy - h * 0.5;
            draw_glass_pill(ctx, [x0, y0, w, h], 3.0, [0.0; 4], color, 1.35);
            draw_glass_pill(
                ctx,
                [x0 + w * 0.22, y0 + h * 0.26, 3.2, 3.2],
                1.6,
                color,
                [0.0; 4],
                0.0,
            );
            unsafe {
                if let (Ok(brush), Some(stroke)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(color), None),
                    create_round_stroke(d2d_factory),
                ) {
                    if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(
                                D2D_POINT_2F { x: x0 + 2.0, y: y0 + h * 0.78 },
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddLines(&[
                                D2D_POINT_2F { x: x0 + w * 0.42, y: y0 + h * 0.48 },
                                D2D_POINT_2F { x: x0 + w * 0.65, y: y0 + h * 0.68 },
                                D2D_POINT_2F { x: x0 + w - 2.0, y: y0 + h * 0.46 },
                            ]);
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            ctx.DrawGeometry(&geom, &brush, 1.3, &stroke);
                        }
                    }
                }
            }
        }
        SettingsTab::Updates => {
            // Circular update ring + center arrow
            let r = s * 0.34;
            unsafe {
                if let (Ok(brush), Some(stroke)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(color), None),
                    create_round_stroke(d2d_factory),
                ) {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.35,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx, y: cy - r * 0.45 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.45 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx - r * 0.35, y: cy + r * 0.12 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.48 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx + r * 0.35, y: cy + r * 0.12 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.48 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                }
            }
        }
    }
}

fn draw_monitor_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], portrait: bool, color: [f32; 4]) {
    let s = rect[2].min(rect[3]);
    let (w, h) = if portrait {
        (s * 0.54, s * 0.76)
    } else {
        (s * 0.80, s * 0.56)
    };
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5 - 1.0;
    let x0 = cx - w * 0.5;
    let y0 = cy - h * 0.5;
    draw_glass_pill(ctx, [x0, y0, w, h], 2.5, [0.0; 4], color, 1.35);
    // Mini dock pill inside bottom of monitor + stand base
    draw_glass_pill(
        ctx,
        [cx - w * 0.28, y0 + h - 3.6, w * 0.56, 1.8],
        0.9,
        color,
        [0.0; 4],
        0.0,
    );
    draw_glass_pill(
        ctx,
        [cx - w * 0.22, y0 + h + 1.8, w * 0.44, 1.5],
        0.75,
        color,
        [0.0; 4],
        0.0,
    );
}

fn draw_widget_kind_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    kind: WidgetKind,
    rect: [f32; 4],
    color: [f32; 4],
) {
    match kind {
        WidgetKind::MediaPlayer => draw_music_icon(ctx, d2d_factory, rect, color),
        WidgetKind::ClockCalendar | WidgetKind::AlarmStopwatch => {
            draw_timer_icon(ctx, d2d_factory, rect, color);
        }
        WidgetKind::SystemMonitor => draw_telemetry_icon(ctx, rect, color),
        WidgetKind::Battery => {
            let bw = rect[2] * 0.78;
            let bh = rect[3] * 0.48;
            let bx = rect[0] + (rect[2] - bw) * 0.5 - 1.0;
            let by = rect[1] + (rect[3] - bh) * 0.5;
            draw_glass_pill(ctx, [bx, by, bw, bh], 2.5, [0.0; 4], color, 1.35);
            draw_glass_pill(
                ctx,
                [bx + bw + 1.0, by + bh * 0.26, 2.0, bh * 0.48],
                0.9,
                color,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [bx + 2.5, by + 2.5, (bw - 5.0) * 0.68, bh - 5.0],
                1.2,
                color,
                [0.0; 4],
                0.0,
            );
        }
        WidgetKind::TodoNotes => {
            let x0 = rect[0] + rect[2] * 0.22;
            let w = rect[2] * 0.56;
            for row in 0..3 {
                let y = rect[1] + rect[3] * (0.28 + row as f32 * 0.21);
                draw_glass_pill(ctx, [x0, y, 3.0, 3.0], 1.5, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [x0 + 5.5, y + 0.5, w - 5.5, 2.0], 1.0, color, [0.0; 4], 0.0);
            }
        }
        WidgetKind::Calculator => {
            // Minimalist calculator bezel: top readout bar + 3x2 keypad dots
            let w = rect[2] * 0.68;
            let h = rect[3] * 0.80;
            let x0 = rect[0] + (rect[2] - w) * 0.5;
            let y0 = rect[1] + (rect[3] - h) * 0.5;
            draw_glass_pill(ctx, [x0, y0, w, h], 3.0, [0.0; 4], color, 1.3);
            draw_glass_pill(
                ctx,
                [x0 + 2.5, y0 + 2.5, w - 5.0, (h * 0.24).max(3.0)],
                1.2,
                color,
                [0.0; 4],
                0.0,
            );
            let cols = 3;
            let rows = 2;
            let dot = 2.4;
            let gx = (w - 5.0 - cols as f32 * dot) / (cols - 1) as f32;
            let gy = (h * 0.44 - rows as f32 * dot) / (rows - 1).max(1) as f32;
            for r in 0..rows {
                for c in 0..cols {
                    let dx = x0 + 2.5 + c as f32 * (dot + gx);
                    let dy = y0 + h * 0.44 + r as f32 * (dot + gy);
                    draw_glass_pill(ctx, [dx, dy, dot, dot], dot * 0.5, color, [0.0; 4], 0.0);
                }
            }
        }
    }
}

fn push_clipped_hit(
    hits: &mut Vec<HitZone>,
    rect: [f32; 4],
    btn: HitBtn,
    clip_top: f32,
    clip_bottom: f32,
) {
    let top = rect[1].max(clip_top);
    let bottom = (rect[1] + rect[3]).min(clip_bottom);
    if bottom - top > 1.0 && rect[2] > 1.0 {
        hits.push(HitZone {
            rect: [rect[0], top, rect[2], bottom - top],
            btn,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_btn(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    hits: &mut Vec<HitZone>,
    rect: [f32; 4],
    label: &str,
    btn: HitBtn,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    accented: bool,
    disabled: bool,
    cursor_dip: Option<[f32; 2]>,
    clip_top: f32,
    clip_bottom: f32,
) {
    let hovered = !disabled && pt_in(cursor_dip, rect);
    let fill = if accented {
        [
            accent[0],
            accent[1],
            accent[2],
            if tokens.dark {
                if hovered { 0.30 } else { 0.22 }
            } else if hovered {
                0.22
            } else {
                0.15
            },
        ]
    } else {
        surface_fill(tokens, if hovered { 0.13 } else { 0.075 })
    };
    let border = if accented {
        [accent[0], accent[1], accent[2], 0.38]
    } else {
        hairline_color(tokens, if hovered { 0.22 } else { 0.14 })
    };
    let mut text_col = if accented {
        tokens.text_primary
    } else {
        tokens.text_secondary
    };
    if disabled {
        text_col[3] *= 0.42;
    }
    draw_glass_pill(ctx, rect, 7.0, fill, border, 0.75);
    draw_text_centered(ctx, dwrite, label, rect, 11.0, 600, text_col);
    if !disabled {
        push_clipped_hit(hits, rect, btn, clip_top, clip_bottom);
    }
}

struct ScrollViewport {
    top: f32,
    bottom: f32,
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
    let sel_mon = view.sel_mon;
    let banner = view.banner;
    let autostart = view.autostart;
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
    draw_brand_mark(ctx, [pad + 18.0, pad + 18.0, 24.0, 24.0], accent, tokens.specular);
    draw_text(
        ctx,
        dwrite,
        "MiniGlass",
        [pad + 50.0, pad + 15.0, 144.0, 22.0],
        16.5,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        "Control Center",
        [pad + 50.0, pad + 35.0, 144.0, 16.0],
        10.5,
        500,
        sec,
        false,
        false,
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
    let tabs = [
        (SettingsTab::Modules, "Modules & Safety"),
        (SettingsTab::Themes, "Themes & Glass"),
        (SettingsTab::Dock, "Dock & Monitors"),
        (SettingsTab::Launcher, "Launcher & Win Key"),
        (SettingsTab::Widgets, "Widgets & Snap"),
        (SettingsTab::ContextMenu, "Right-Click Menu"),
        (SettingsTab::Battery, "Peripherals & Battery"),
        (SettingsTab::WallpaperOled, "Wallpaper & OLED"),
        (SettingsTab::Updates, "Updates & About"),
    ];
    let mut ty = pad + 68.0;
    for (t, label) in tabs {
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
    let header_y = pad + 18.0;

    let (tab_title, tab_sub) = match tab {
        SettingsTab::Modules => (
            "Modules & Safety",
            "Toggle desktop surfaces independently with instant rollback",
        ),
        SettingsTab::Themes => (
            "Themes & Glass",
            "Choose a surface preset and adaptive or manual accent color",
        ),
        SettingsTab::Dock => (
            "Dock & Monitors",
            "Per-monitor edge placement, HaloBar widgets, and pinned apps",
        ),
        SettingsTab::Launcher => (
            "Launcher & Win Key",
            "Launchpad sections, tiles, and Spotlight search shortcuts",
        ),
        SettingsTab::Widgets => (
            "Widgets & Snap",
            "Floating glass desktop widgets with magnetic grid alignment",
        ),
        SettingsTab::ContextMenu => (
            "Right-Click Menu",
            "Customize Liquid Glass context menu scope, categories, and opacity",
        ),
        SettingsTab::Battery => (
            "Peripherals & Battery",
            "Wireless mice, headsets, keyboards, and gamepads battery monitor",
        ),
        SettingsTab::WallpaperOled => (
            "Wallpaper & OLED",
            "Theme wallpaper packs, shader transitions, and OLED screensaver",
        ),
        SettingsTab::Updates => (
            "Updates & About",
            "Version details, open-source license, and background update policy",
        ),
    };
    draw_text(ctx, dwrite, tab_title, [cx, header_y, cw - 44.0, 24.0], 18.5, 600, pri, false, false);
    draw_text(ctx, dwrite, tab_sub, [cx, header_y + 25.0, cw - 44.0, 18.0], 11.8, 400, sec, false, false);

    let vp = ScrollViewport {
        top: header_y + 52.0,
        bottom: dip_h - pad - if !banner.is_empty() && tab != SettingsTab::Updates { 34.0 } else { 14.0 },
    };
    let mut cy = vp.top - scroll_y;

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

    match tab {
        SettingsTab::Modules => {
            draw_section_label(ctx, dwrite, "Active Desktop Surfaces", cx, cy, cw, sec);
            cy += 22.0;

            let items = [
                ("mod_taskbar", "Hide Native Windows Taskbar", cfg.taskbar.hide_native, HitBtn::ToggleTaskbarHide),
                ("mod_dock", "Floating Multi-Monitor Dock", cfg.dock.enabled, HitBtn::ToggleDock),
                ("mod_launcher", "Fullscreen Launcher & Win-Key Hook", cfg.launcher.enabled, HitBtn::ToggleLauncher),
                ("mod_widgets", "Desktop Glass Widgets", cfg.widgets.enabled, HitBtn::ToggleWidgets),
                ("mod_wallpaper", "Wallpaper Shader Manager", cfg.wallpaper.enabled, HitBtn::ToggleWallpaper),
                ("mod_saver", "OLED Animated Screensaver", cfg.screensaver.enabled, HitBtn::ToggleScreensaver),
                ("mod_battery", "Peripheral Batteries Engine", cfg.battery.enabled, HitBtn::ToggleBatteryModule),
                (
                    "mod_context_menu",
                    "Liquid Glass Right-Click Menu",
                    cfg.context_menu.desktop_enabled,
                    HitBtn::ToggleDesktopContextMenu,
                ),
            ];
            let row_h = 43.0;
            let group_h = items.len() as f32 * row_h;
            draw_glass_pill(ctx, [cx, cy, cw, group_h], 14.0, soft_group, card_border, 0.75);

            for (idx, (tkey, lbl, on, act)) in items.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                if pt_in(cursor_dip, r) {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        10.0,
                        surface_fill(tokens, 0.045),
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_text(
                    ctx,
                    dwrite,
                    lbl,
                    [r[0] + 16.0, r[1] + 12.5, cw - 92.0, 20.0],
                    13.0,
                    500,
                    pri,
                    false,
                    false,
                );
                let sw_rect = [r[0] + cw - 58.0, r[1] + 10.5, 42.0, 22.0];
                let sw_prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
                draw_toggle_switch_animated(ctx, sw_rect, sw_prog, accent, tokens);
                if idx + 1 < items.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                push_clipped_hit(hits, r, act.clone(), vp.top, vp.bottom);
                cy += row_h;
            }

            cy += 16.0;
            draw_section_label(ctx, dwrite, "Startup & Safety Recovery", cx, cy, cw, sec);
            cy += 22.0;
            let auto_r = [cx, cy, cw, 44.0];
            draw_glass_pill(ctx, auto_r, 14.0, soft_group, card_border, 0.75);
            draw_text(
                ctx,
                dwrite,
                "Start MiniGlass with Windows",
                [auto_r[0] + 16.0, auto_r[1] + 13.0, cw - 92.0, 20.0],
                13.0,
                500,
                pri,
                false,
                false,
            );
            let auto_prog = step_toggle(toggle_anim, "mod_autostart", autostart, dt, any_anim);
            draw_toggle_switch_animated(
                ctx,
                [auto_r[0] + cw - 58.0, auto_r[1] + 11.0, 42.0, 22.0],
                auto_prog,
                accent,
                tokens,
            );
            push_clipped_hit(hits, auto_r, HitBtn::ToggleAutostart, vp.top, vp.bottom);
            cy += 56.0;

            let b1 = [cx, cy, (cw - 20.0) * 0.36, 38.0];
            let b2 = [cx + b1[2] + 10.0, cy, (cw - 20.0) * 0.42, 38.0];
            let b3 = [b2[0] + b2[2] + 10.0, cy, (cw - 20.0) * 0.22, 38.0];
            draw_glass_pill(
                ctx,
                b1,
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }],
                [accent[0], accent[1], accent[2], 0.36],
                0.8,
            );
            draw_glass_pill(
                ctx,
                b2,
                10.0,
                [0.88, 0.28, 0.34, if tokens.dark { 0.20 } else { 0.14 }],
                [0.92, 0.34, 0.40, 0.36],
                0.8,
            );
            draw_glass_pill(
                ctx,
                b3,
                10.0,
                surface_fill(tokens, 0.08),
                card_border,
                0.8,
            );
            draw_text_centered(ctx, dwrite, "Restore Taskbar", b1, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Restore All Defaults", b2, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Quit", b3, 12.5, 600, pri);
            push_clipped_hit(hits, b1, HitBtn::RestoreTaskbarNow, vp.top, vp.bottom);
            push_clipped_hit(hits, b2, HitBtn::RestoreAllDefaults, vp.top, vp.bottom);
            push_clipped_hit(hits, b3, HitBtn::QuitApp, vp.top, vp.bottom);
            cy += 48.0;
        }
        SettingsTab::Themes => {
            draw_section_label(ctx, dwrite, "Visual Preset", cx, cy, cw, sec);
            cy += 22.0;
            let all_themes = ThemeId::all();
            let row_h = 54.0;
            draw_glass_pill(
                ctx,
                [cx, cy, cw, all_themes.len() as f32 * row_h],
                14.0,
                soft_group,
                card_border,
                0.75,
            );

            for (idx, id) in all_themes.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                let active = cfg.theme == *id;
                if active {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 4.0, r[2] - 8.0, r[3] - 8.0],
                        10.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                        [accent[0], accent[1], accent[2], 0.24],
                        0.75,
                    );
                }
                let t_tok = ThemeTokens::from_preset(*id);
                // Mini material swatch preview card + accent dot
                let sw_box = [r[0] + 14.0, r[1] + 12.0, 38.0, 30.0];
                let sw_fill = if t_tok.oled_pure {
                    [0.01, 0.01, 0.01, 0.98]
                } else if t_tok.dark {
                    [t_tok.tint[0], t_tok.tint[1], t_tok.tint[2], 0.92]
                } else {
                    [0.92, 0.95, 0.99, 0.95]
                };
                draw_glass_pill(
                    ctx,
                    sw_box,
                    8.0,
                    sw_fill,
                    if t_tok.dark {
                        [1.0, 1.0, 1.0, 0.22]
                    } else {
                        [0.10, 0.14, 0.22, 0.24]
                    },
                    0.9,
                );
                draw_glass_pill(
                    ctx,
                    [sw_box[0] + 13.0, sw_box[1] + 9.0, 12.0, 12.0],
                    6.0,
                    t_tok.default_accent,
                    [0.0; 4],
                    0.0,
                );

                let desc = match id {
                    ThemeId::LiquidGlass => "Refractive translucent glass with directional specular rim",
                    ThemeId::FrostedMatte => "Soft diffused blur surface without chromatic refraction",
                    ThemeId::OledPure => "True #000000 canvas with low-luminance anti-burn-in borders",
                    ThemeId::CrystalLight => "Airy high-clarity light glass tuned for bright desktops",
                };
                draw_text(
                    ctx,
                    dwrite,
                    id.display_name(),
                    [r[0] + 64.0, r[1] + 9.5, cw - 110.0, 18.0],
                    13.2,
                    600,
                    pri,
                    false,
                    false,
                );
                draw_text(
                    ctx,
                    dwrite,
                    desc,
                    [r[0] + 64.0, r[1] + 28.0, cw - 110.0, 16.0],
                    11.2,
                    400,
                    sec,
                    false,
                    false,
                );
                draw_checkbox_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + cw - 34.0, r[1] + 18.0, 18.0, 18.0],
                    active,
                    accent,
                    hairline_color(tokens, 0.25),
                );
                if idx + 1 < all_themes.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                push_clipped_hit(hits, r, HitBtn::SetTheme(*id), vp.top, vp.bottom);
                cy += row_h;
            }

            cy += 18.0;
            draw_section_label(ctx, dwrite, "Accent Color Source", cx, cy, cw, sec);
            cy += 22.0;
            let seg_w = (cw - 10.0) * 0.5;
            let m1 = [cx, cy, seg_w, 36.0];
            let m2 = [cx + seg_w + 10.0, cy, seg_w, 36.0];
            let adapt_on = cfg.accent_mode == AccentMode::AdaptiveWallpaper;
            draw_glass_pill(
                ctx,
                m1,
                10.0,
                if adapt_on {
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }]
                } else {
                    soft_group
                },
                if adapt_on { [accent[0], accent[1], accent[2], 0.36] } else { card_border },
                0.8,
            );
            draw_glass_pill(
                ctx,
                m2,
                10.0,
                if !adapt_on {
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }]
                } else {
                    soft_group
                },
                if !adapt_on { [accent[0], accent[1], accent[2], 0.36] } else { card_border },
                0.8,
            );
            draw_text_centered(ctx, dwrite, "Adaptive Wallpaper", m1, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Manual Accent", m2, 12.5, 600, pri);
            push_clipped_hit(hits, m1, HitBtn::SetAccentMode(AccentMode::AdaptiveWallpaper), vp.top, vp.bottom);
            push_clipped_hit(hits, m2, HitBtn::SetAccentMode(AccentMode::Manual), vp.top, vp.bottom);
            cy += 48.0;

            let swatches = ["#6BB8FF", "#9C7CFF", "#FF6B9C", "#4ADE80", "#FBBF24", "#F87171"];
            for (i, hex) in swatches.iter().enumerate() {
                let sr = [cx + i as f32 * 46.0, cy, 34.0, 34.0];
                let rgba = miniglass_core::Rgba::from_hex(hex).unwrap().to_array();
                let is_sel = cfg.accent_mode == AccentMode::Manual
                    && cfg.manual_accent_hex.eq_ignore_ascii_case(hex);
                draw_glass_pill(
                    ctx,
                    sr,
                    17.0,
                    rgba,
                    if is_sel { pri } else { hairline_color(tokens, 0.18) },
                    if is_sel { 2.2 } else { 0.8 },
                );
                if is_sel {
                    draw_glass_pill(
                        ctx,
                        [sr[0] + 12.0, sr[1] + 12.0, 10.0, 10.0],
                        5.0,
                        [1.0, 1.0, 1.0, 0.94],
                        [0.0; 4],
                        0.0,
                    );
                }
                push_clipped_hit(hits, sr, HitBtn::SetManualAccent((*hex).into()), vp.top, vp.bottom);
            }
            let badge_txt = if adapt_on {
                "Source: Wallpaper Palette".to_string()
            } else {
                format!("Manual: {}", cfg.manual_accent_hex.to_uppercase())
            };
            let badge_r = [cx + cw - 196.0, cy + 3.0, 196.0, 28.0];
            draw_glass_pill(ctx, badge_r, 9.0, soft_group, card_border, 0.75);
            draw_text_centered(ctx, dwrite, &badge_txt, badge_r, 11.5, 600, sec);
            cy += 48.0;

            draw_section_label(
                ctx,
                dwrite,
                &format!("Glass Presets for {}", cfg.theme.display_name()),
                cx,
                cy,
                cw,
                sec,
            );
            cy += 22.0;

            let presets = glass_presets_for_theme(cfg.theme);
            let pw = (cw - 16.0) / 3.0;
            let ph = 74.0;
            for (i, preset) in presets.iter().enumerate() {
                let pr = [cx + i as f32 * (pw + 8.0), cy, pw, ph];
                let active = preset.matches(&cfg.glass);
                let hovered = pt_in(cursor_dip, pr);
                let fill = if active {
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }]
                } else if hovered {
                    surface_fill(tokens, 0.10)
                } else {
                    soft_group
                };
                let border = if active {
                    [accent[0], accent[1], accent[2], 0.48]
                } else {
                    card_border
                };
                draw_glass_pill(ctx, pr, 12.0, fill, border, if active { 1.1 } else { 0.75 });
                draw_text(
                    ctx,
                    dwrite,
                    preset.name,
                    [pr[0] + 12.0, pr[1] + 9.0, pw - 24.0, 18.0],
                    12.4,
                    600,
                    pri,
                    false,
                    true,
                );
                draw_text(
                    ctx,
                    dwrite,
                    preset.subtitle,
                    [pr[0] + 12.0, pr[1] + 27.0, pw - 24.0, 15.0],
                    10.2,
                    400,
                    sec,
                    false,
                    true,
                );
                let stats_lbl = format!(
                    "Dock {:.0}% · UI {:.0}%",
                    preset.dock * 100.0,
                    preset.launcher * 100.0
                );
                let pill_r = [pr[0] + 10.0, pr[1] + 46.0, pw - 20.0, 20.0];
                draw_glass_pill(
                    ctx,
                    pill_r,
                    6.0,
                    surface_fill(tokens, if active { 0.12 } else { 0.06 }),
                    [0.0; 4],
                    0.0,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &stats_lbl,
                    pill_r,
                    10.2,
                    600,
                    if active { pri } else { sec },
                );
                push_clipped_hit(hits, pr, HitBtn::ApplyThemeGlassPreset(i), vp.top, vp.bottom);
            }
            cy += ph + 16.0;

            draw_section_label(ctx, dwrite, "Glass Opacity & Transparency", cx, cy, cw, sec);
            cy += 22.0;

            let toggle_h = 48.0;
            let slider_h = 50.0;
            let slider_specs: Vec<(&str, f32, GlassSliderKind)> = if cfg.glass.sync_all {
                vec![(
                    "Master Glass Opacity (All Surfaces)",
                    cfg.glass.master,
                    GlassSliderKind::Master,
                )]
            } else {
                vec![
                    ("Dock", cfg.glass.dock, GlassSliderKind::Dock),
                    ("Desktop Widgets", cfg.glass.widgets, GlassSliderKind::Widgets),
                    (
                        "Launcher & Spotlight",
                        cfg.glass.launcher,
                        GlassSliderKind::Launcher,
                    ),
                    (
                        "Tray & Dock Popups",
                        cfg.glass.popups,
                        GlassSliderKind::Popups,
                    ),
                    (
                        "Right-Click Menu",
                        cfg.glass.context_menu,
                        GlassSliderKind::ContextMenu,
                    ),
                    ("Settings Window", cfg.glass.settings, GlassSliderKind::Settings),
                ]
            };
            let card_h = toggle_h + slider_specs.len() as f32 * slider_h;
            draw_glass_pill(ctx, [cx, cy, cw, card_h], 14.0, soft_group, card_border, 0.75);

            let sync_r = [cx, cy, cw, toggle_h];
            if pt_in(cursor_dip, sync_r) {
                draw_glass_pill(
                    ctx,
                    [sync_r[0] + 4.0, sync_r[1] + 3.0, sync_r[2] - 8.0, sync_r[3] - 6.0],
                    10.0,
                    surface_fill(tokens, 0.045),
                    [0.0; 4],
                    0.0,
                );
            }
            draw_text(
                ctx,
                dwrite,
                "Sync All Surfaces",
                [sync_r[0] + 16.0, sync_r[1] + 7.5, cw - 92.0, 18.0],
                12.8,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                "Share one master glass opacity across Dock, Widgets, Launcher, and Popups",
                [sync_r[0] + 16.0, sync_r[1] + 25.5, cw - 92.0, 15.0],
                10.6,
                400,
                sec,
                false,
                false,
            );
            let sw_anim = step_toggle(toggle_anim, "glass_sync_all", cfg.glass.sync_all, dt, any_anim);
            draw_toggle_switch_animated(
                ctx,
                [sync_r[0] + cw - 58.0, sync_r[1] + 13.0, 42.0, 22.0],
                sw_anim,
                accent,
                tokens,
            );
            push_clipped_hit(hits, sync_r, HitBtn::ToggleGlassSyncAll, vp.top, vp.bottom);
            cy += toggle_h;

            for (label, val, kind) in &slider_specs {
                draw_hairline_h(ctx, cx + 16.0, cy, cw - 32.0, row_divider);
                let s_rect = [cx, cy, cw, slider_h];
                draw_glass_opacity_slider_row(
                    ctx,
                    dwrite,
                    hits,
                    s_rect,
                    label,
                    *val,
                    *kind,
                    tokens,
                    accent,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
                cy += slider_h;
            }
            cy += 12.0;
        }
        SettingsTab::Dock => {
            draw_section_label(ctx, dwrite, "Display Target", cx, cy, cw, sec);
            cy += 22.0;
            let row_m = 34.0;
            let total_rows = 1 + monitors.len();
            draw_glass_pill(
                ctx,
                [cx, cy, cw, total_rows as f32 * row_m],
                14.0,
                soft_group,
                card_border,
                0.75,
            );

            // Global "All Monitors" row
            let all_r = [cx, cy, cw, row_m];
            let all_sel = sel_mon.is_none();
            if all_sel {
                draw_glass_pill(
                    ctx,
                    [all_r[0] + 4.0, all_r[1] + 3.0, all_r[2] - 8.0, all_r[3] - 6.0],
                    9.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.12 }],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
            } else if pt_in(cursor_dip, all_r) {
                draw_glass_pill(
                    ctx,
                    [all_r[0] + 4.0, all_r[1] + 3.0, all_r[2] - 8.0, all_r[3] - 6.0],
                    9.0,
                    surface_fill(tokens, 0.045),
                    [0.0; 4],
                    0.0,
                );
            }
            draw_widget_icon(
                ctx,
                [all_r[0] + 14.0, all_r[1] + 8.0, 18.0, 18.0],
                if all_sel { accent } else { sec },
            );
            let all_desc = format!(
                "All Monitors - Apply changes across {} displays",
                monitors.len().max(1)
            );
            draw_text(
                ctx,
                dwrite,
                &all_desc,
                [all_r[0] + 42.0, all_r[1] + 8.0, cw - 126.0, 18.0],
                12.5,
                if all_sel { 600 } else { 500 },
                pri,
                false,
                false,
            );
            let gp = [all_r[0] + cw - 78.0, all_r[1] + 6.0, 64.0, 22.0];
            draw_glass_pill(
                ctx,
                gp,
                7.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }],
                [accent[0], accent[1], accent[2], 0.32],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "Global", gp, 10.6, 600, pri);
            if !monitors.is_empty() {
                draw_hairline_h(ctx, cx + 16.0, cy + row_m, cw - 32.0, row_divider);
            }
            push_clipped_hit(hits, all_r, HitBtn::SelectAllMonitors, vp.top, vp.bottom);
            cy += row_m;

            for (i, m) in monitors.iter().enumerate() {
                let r = [cx, cy, cw, row_m];
                let sel = sel_mon == Some(i);
                if sel {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        9.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.12 }],
                        [accent[0], accent[1], accent[2], 0.28],
                        0.75,
                    );
                } else if pt_in(cursor_dip, r) {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        9.0,
                        surface_fill(tokens, 0.045),
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_monitor_icon(
                    ctx,
                    [r[0] + 14.0, r[1] + 8.0, 18.0, 18.0],
                    m.is_portrait,
                    if sel { accent } else { sec },
                );
                let orient = if m.is_portrait { "Portrait" } else { "Landscape" };
                let desc = format!(
                    "{} - {}x{} @ {}Hz ({:.0}% {})",
                    m.id,
                    m.width,
                    m.height,
                    m.refresh_hz,
                    m.scale_factor * 100.0,
                    orient,
                );
                let badge_reserve = if m.is_primary { 90.0 } else { 20.0 };
                draw_text(
                    ctx,
                    dwrite,
                    &desc,
                    [r[0] + 42.0, r[1] + 8.0, cw - 42.0 - badge_reserve, 18.0],
                    12.5,
                    if sel { 600 } else { 500 },
                    pri,
                    false,
                    false,
                );
                if m.is_primary {
                    let pr = [r[0] + cw - 78.0, r[1] + 6.0, 64.0, 22.0];
                    draw_glass_pill(
                        ctx,
                        pr,
                        7.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.14 }],
                        [accent[0], accent[1], accent[2], 0.34],
                        0.75,
                    );
                    draw_text_centered(ctx, dwrite, "Primary", pr, 10.6, 600, pri);
                }
                if i + 1 < monitors.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_m, cw - 32.0, row_divider);
                }
                push_clipped_hit(hits, r, HitBtn::SelectMonitor(i), vp.top, vp.bottom);
                cy += row_m;
            }

            let target_title = if let Some(idx) = sel_mon {
                monitors
                    .get(idx)
                    .map(|m| format!("Dock Configuration: {}", m.id))
                    .unwrap_or_else(|| "Dock Configuration".into())
            } else {
                "Dock Configuration: All Monitors".into()
            };
            cy += 14.0;
            draw_section_label(ctx, dwrite, &target_title, cx, cy, cw, sec);
            cy += 22.0;

            let (dock_on, pos_opt, vis_opt, show_on_desktop, enable_lbl) = if let Some(idx) = sel_mon {
                if let Some(m) = monitors.get(idx) {
                    let mc = cfg.dock.config_for_monitor(&m.id);
                    (
                        mc.enabled,
                        Some(mc.position),
                        Some(mc.visibility),
                        mc.auto_hide_show_on_desktop,
                        format!("Dock Enabled on {}", m.id),
                    )
                } else {
                    (
                        cfg.dock.default_monitor.enabled,
                        Some(cfg.dock.default_monitor.position),
                        Some(cfg.dock.default_monitor.visibility),
                        cfg.dock.default_monitor.auto_hide_show_on_desktop,
                        "Dock Enabled".into(),
                    )
                }
            } else {
                let all_on = if monitors.is_empty() {
                    cfg.dock.default_monitor.enabled
                } else {
                    monitors
                        .iter()
                        .all(|m| cfg.dock.config_for_monitor(&m.id).enabled)
                };
                let all_desktop_on = if monitors.is_empty() {
                    cfg.dock.default_monitor.auto_hide_show_on_desktop
                } else {
                    monitors
                        .iter()
                        .all(|m| cfg.dock.config_for_monitor(&m.id).auto_hide_show_on_desktop)
                };
                (
                    all_on,
                    consensus_position(cfg, monitors),
                    consensus_visibility(cfg, monitors),
                    all_desktop_on,
                    "Dock Enabled (All Monitors)".into(),
                )
            };

            let pos_label = match pos_opt {
                Some(DockPosition::Bottom) => "Bottom",
                Some(DockPosition::Top) => "Top",
                Some(DockPosition::Left) => "Left",
                Some(DockPosition::Right) => "Right",
                None => "Mixed",
            };
            let vis_label = match vis_opt {
                Some(DockVisibilityMode::ReserveWorkArea) => "Reserve Space (No Overlap)",
                Some(DockVisibilityMode::AlwaysOnTop) => "Float Above Windows",
                Some(DockVisibilityMode::AutoHide) => "Auto-Hide",
                None => "Mixed",
            };

            let row_h = 40.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 9.0], 14.0, soft_group, card_border, 0.75);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, &enable_lbl, [r1[0] + 16.0, r1[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let mon_prog = step_toggle(toggle_anim, "dock_mon_enabled", dock_on, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 9.0, 42.0, 22.0], mon_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r1, HitBtn::ToggleMonitorDock, vp.top, vp.bottom);
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Dock Edge Position", [r2[0] + 16.0, r2[1] + 11.0, cw * 0.48, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r2, pos_label, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r2, HitBtn::CycleDockPos, vp.top, vp.bottom);
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Visibility Mode", [r3[0] + 16.0, r3[1] + 11.0, cw * 0.44, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r3, vis_label, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r3, HitBtn::CycleDockVisibility, vp.top, vp.bottom);
            cy += row_h;

            let r3b = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Auto-Hide Only on Overlap / Fullscreen", [r3b[0] + 16.0, r3b[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let desk_prog = step_toggle(toggle_anim, "dock_autohide_desktop", show_on_desktop, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r3b[0] + cw - 58.0, r3b[1] + 9.0, 42.0, 22.0], desk_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r3b, HitBtn::ToggleDockAutoHideDesktop, vp.top, vp.bottom);
            cy += row_h;

            let r4 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "24-Hour Clock Format", [r4[0] + 16.0, r4[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let clk_prog = step_toggle(toggle_anim, "dock_clock_24h", cfg.dock.clock_24h, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r4[0] + cw - 58.0, r4[1] + 9.0, 42.0, 22.0], clk_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r4, HitBtn::ToggleDockClock24h, vp.top, vp.bottom);
            cy += row_h;

            let r4b = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Show Seconds in Dock Clock", [r4b[0] + 16.0, r4b[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let sec_prog = step_toggle(toggle_anim, "dock_clock_seconds", cfg.dock.clock_show_seconds, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r4b[0] + cw - 58.0, r4b[1] + 9.0, 42.0, 22.0], sec_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r4b, HitBtn::ToggleDockClockSeconds, vp.top, vp.bottom);
            cy += row_h;

            let r5 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Show Live Lyrics in Dock", [r5[0] + 16.0, r5[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let lyr_prog = step_toggle(toggle_anim, "dock_lyrics", cfg.dock.show_lyrics_in_dock, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r5[0] + cw - 58.0, r5[1] + 9.0, 42.0, 22.0], lyr_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r5, HitBtn::ToggleDockLyrics, vp.top, vp.bottom);
            cy += row_h;

            let r6 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Weather Temperature Unit", [r6[0] + 16.0, r6[1] + 11.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
            let temp_lbl = if cfg.dock.weather_fahrenheit { "Fahrenheit (F)" } else { "Celsius (C)" };
            draw_value_pill(ctx, dwrite, r6, temp_lbl, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r6, HitBtn::ToggleWeatherFahrenheit, vp.top, vp.bottom);
            cy += row_h;

            let r7 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Windows Taskbar Apps", [r7[0] + 16.0, r7[1] + 11.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r7, "Import Pinned", tokens, accent, true);
            push_clipped_hit(hits, r7, HitBtn::ImportPinnedApps, vp.top, vp.bottom);
            cy += row_h + 16.0;

            // HaloBar Dock Widgets section
            draw_section_label(ctx, dwrite, "HaloBar Dock Widgets & Order", cx, cy, cw * 0.6, sec);
            let add_btn_r = [cx + cw - 178.0, cy - 4.0, 178.0, 24.0];
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                add_btn_r,
                "+ Add Custom Shortcut",
                HitBtn::AddCustomDockButton,
                tokens,
                accent,
                true,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            cy += 24.0;

            let active_mcfg = active_dock_monitor_cfg(cfg, monitors, sel_mon);
            let dock_widgets: Vec<DockWidgetConfig> = active_mcfg
                .effective_widgets(&cfg.dock.custom_buttons)
                .into_iter()
                .filter(|w| !matches!(w.kind, DockWidgetKind::Launcher | DockWidgetKind::AppsStrip))
                .collect();
            let w_row_h = 38.0;
            if !dock_widgets.is_empty() {
                draw_glass_pill(
                    ctx,
                    [cx, cy, cw, dock_widgets.len() as f32 * w_row_h],
                    14.0,
                    soft_group,
                    card_border,
                    0.75,
                );
                for (wi, dw) in dock_widgets.iter().enumerate() {
                    let wr = [cx, cy, cw, w_row_h];
                    let is_hl = view.highlighted_dock_widget_id == Some(dw.id.as_str());
                    if is_hl {
                        draw_glass_pill(
                            ctx,
                            [wr[0] + 4.0, wr[1] + 3.0, wr[2] - 8.0, wr[3] - 6.0],
                            9.0,
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                            [accent[0], accent[1], accent[2], 0.30],
                            0.75,
                        );
                    }
                    let title = if dw.kind == DockWidgetKind::CustomButton && !dw.label.is_empty() {
                        format!("{} ({})", dw.label, dw.command)
                    } else {
                        dw.kind.display_name().to_string()
                    };
                    draw_text(
                        ctx,
                        dwrite,
                        &title,
                        [wr[0] + 16.0, wr[1] + 10.0, cw - 230.0, 18.0],
                        12.4,
                        if dw.visible { 600 } else { 400 },
                        if dw.visible { pri } else { sec },
                        false,
                        false,
                    );

                    let zone_lbl = match dw.zone {
                        DockZone::Left => "Left",
                        DockZone::Center => "Center",
                        DockZone::Right => "Right",
                    };
                    let mut bx = wr[0] + cw - 208.0;
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [bx, wr[1] + 7.0, 52.0, 24.0],
                        zone_lbl,
                        HitBtn::CycleDockWidgetZone {
                            widget_id: dw.id.clone(),
                        },
                        tokens,
                        accent,
                        false,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    bx += 56.0;
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [bx, wr[1] + 7.0, 28.0, 24.0],
                        "<",
                        HitBtn::MoveDockWidget {
                            widget_id: dw.id.clone(),
                            delta: -1,
                        },
                        tokens,
                        accent,
                        false,
                        !dw.visible,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    bx += 32.0;
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [bx, wr[1] + 7.0, 28.0, 24.0],
                        ">",
                        HitBtn::MoveDockWidget {
                            widget_id: dw.id.clone(),
                            delta: 1,
                        },
                        tokens,
                        accent,
                        false,
                        !dw.visible,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    bx += 34.0;
                    if dw.kind == DockWidgetKind::CustomButton {
                        draw_compact_btn(
                            ctx,
                            dwrite,
                            hits,
                            [bx, wr[1] + 7.0, 24.0, 24.0],
                            "x",
                            HitBtn::RemoveCustomDockButton { id: dw.id.clone() },
                            tokens,
                            accent,
                            false,
                            false,
                            cursor_dip,
                            vp.top,
                            vp.bottom,
                        );
                    }
                    let vis_btn = [wr[0] + cw - 52.0, wr[1] + 7.0, 38.0, 24.0];
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        vis_btn,
                        if dw.visible { "On" } else { "Off" },
                        HitBtn::ToggleDockWidget {
                            widget_id: dw.id.clone(),
                            kind: dw.kind,
                        },
                        tokens,
                        accent,
                        dw.visible,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    if wi + 1 < dock_widgets.len() {
                        draw_hairline_h(ctx, cx + 16.0, cy + w_row_h, cw - 32.0, row_divider);
                    }
                    cy += w_row_h;
                }
            }
            cy += 16.0;

            // Pinned Apps list with Move Up/Left, Move Down/Right, Remove
            draw_section_label(
                ctx,
                dwrite,
                &format!("Pinned Dock Apps ({})", cfg.dock.pinned_apps.len()),
                cx,
                cy,
                cw,
                sec,
            );
            cy += 22.0;
            let p_row_h = 38.0;
            if cfg.dock.pinned_apps.is_empty() {
                let empty_r = [cx, cy, cw, 40.0];
                draw_glass_pill(ctx, empty_r, 12.0, soft_group, card_border, 0.75);
                draw_text(
                    ctx,
                    dwrite,
                    "No pinned apps. Right-click any running app on the Dock to pin it.",
                    [empty_r[0] + 16.0, empty_r[1] + 11.0, cw - 32.0, 18.0],
                    12.0,
                    400,
                    sec,
                    false,
                    false,
                );
                cy += 50.0;
            } else {
                draw_glass_pill(
                    ctx,
                    [cx, cy, cw, cfg.dock.pinned_apps.len() as f32 * p_row_h],
                    14.0,
                    soft_group,
                    card_border,
                    0.75,
                );
                let total_pinned = cfg.dock.pinned_apps.len();
                for (pi, app) in cfg.dock.pinned_apps.iter().enumerate() {
                    let pr = [cx, cy, cw, p_row_h];
                    if view.highlighted_pinned_idx == Some(pi) {
                        draw_glass_pill(
                            ctx,
                            [pr[0] + 4.0, pr[1] + 3.0, pr[2] - 8.0, pr[3] - 6.0],
                            9.0,
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                            [accent[0], accent[1], accent[2], 0.30],
                            0.75,
                        );
                    }
                    let label = format!("{}. {}  ({})", pi + 1, app.name, app.exec_path);
                    draw_text(
                        ctx,
                        dwrite,
                        &label,
                        [pr[0] + 16.0, pr[1] + 10.0, cw - 178.0, 18.0],
                        12.3,
                        500,
                        pri,
                        false,
                        false,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [pr[0] + cw - 156.0, pr[1] + 7.0, 34.0, 24.0],
                        "Up",
                        HitBtn::MovePinnedApp { index: pi, delta: -1 },
                        tokens,
                        accent,
                        false,
                        pi == 0,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [pr[0] + cw - 118.0, pr[1] + 7.0, 44.0, 24.0],
                        "Down",
                        HitBtn::MovePinnedApp { index: pi, delta: 1 },
                        tokens,
                        accent,
                        false,
                        pi + 1 >= total_pinned,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [pr[0] + cw - 68.0, pr[1] + 7.0, 56.0, 24.0],
                        "Remove",
                        HitBtn::RemovePinnedApp { index: pi },
                        tokens,
                        accent,
                        false,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    if pi + 1 < total_pinned {
                        draw_hairline_h(ctx, cx + 16.0, cy + p_row_h, cw - 32.0, row_divider);
                    }
                    cy += p_row_h;
                }
                cy += 12.0;
            }
        }
        SettingsTab::Launcher => {
            draw_section_label(ctx, dwrite, "Activation & Display", cx, cy, cw, sec);
            cy += 22.0;

            let row_h = 44.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

            let hotkey_label = match cfg.launcher.hotkey_mode {
                LauncherHotkeyMode::WinKeySolo => "Win Key (Solo)",
                LauncherHotkeyMode::AltSpace => "Alt + Space",
                LauncherHotkeyMode::Both => "Win Key + Alt + Space",
            };
            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Activation Hotkey", [r1[0] + 16.0, r1[1] + 13.0, cw * 0.46, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r1, hotkey_label, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r1, HitBtn::CycleHotkeyMode, vp.top, vp.bottom);
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Open on Cursor Monitor", [r2[0] + 16.0, r2[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let cur_mon_prog = step_toggle(toggle_anim, "launch_cursor_mon", cfg.launcher.open_on_cursor_monitor, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 11.0, 42.0, 22.0], cur_mon_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r2, HitBtn::ToggleCursorMonitor, vp.top, vp.bottom);
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Default Launchpad Grid Columns", [r3[0] + 16.0, r3[1] + 13.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(
                ctx,
                dwrite,
                r3,
                &format!("{} Columns", cfg.launcher.columns),
                tokens,
                accent,
                true,
            );
            push_clipped_hit(hits, r3, HitBtn::CycleLaunchpadColumns, vp.top, vp.bottom);
            cy += row_h + 16.0;

            draw_section_label(ctx, dwrite, "Launchpad Layout & Tiles", cx, cy, cw, sec);
            cy += 22.0;

            let edit_card = [cx, cy, cw, 92.0];
            draw_glass_pill(ctx, edit_card, 14.0, soft_group, card_border, 0.75);
            draw_text(
                ctx,
                dwrite,
                "Edit Sections & Tiles Directly in Launchpad",
                [edit_card[0] + 16.0, edit_card[1] + 12.0, cw - 32.0, 20.0],
                13.0,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                "Add, rename, reorder, drag-and-drop, or right-click tiles and sections directly inside the Launchpad overlay.",
                [edit_card[0] + 16.0, edit_card[1] + 32.0, cw - 240.0, 36.0],
                11.4,
                400,
                sec,
                false,
                true,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [edit_card[0] + cw - 208.0, edit_card[1] + 30.0, 192.0, 32.0],
                "Open Launchpad in Edit Mode",
                HitBtn::OpenLaunchpadEdit,
                tokens,
                accent,
                true,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            cy += 108.0;

            draw_section_label(ctx, dwrite, "Windows Shortcut Pass-Through", cx, cy, cw, sec);
            cy += 22.0;
            let info_r = [cx, cy, cw, 108.0];
            draw_glass_pill(ctx, info_r, 14.0, soft_group, card_border, 0.75);
            draw_text(
                ctx,
                dwrite,
                "Only a standalone Win key press and release toggles Launchpad. System shortcuts pass straight through to Windows untouched:",
                [info_r[0] + 16.0, info_r[1] + 14.0, cw - 32.0, 38.0],
                12.2,
                400,
                sec,
                false,
                true,
            );

            let keycaps = ["Win + E", "Win + R", "Win + Shift + S", "Win + L", "Win + Tab", "Win + 1..9"];
            let mut kx = info_r[0] + 16.0;
            let ky = info_r[1] + 64.0;
            for cap in keycaps {
                let kw = cap.len() as f32 * 6.8 + 18.0;
                if kx + kw > info_r[0] + cw - 12.0 {
                    break;
                }
                let kr = [kx, ky, kw, 26.0];
                draw_glass_pill(ctx, kr, 7.0, surface_fill(tokens, 0.08), card_border, 0.75);
                draw_text_centered(ctx, dwrite, cap, kr, 11.0, 600, pri);
                kx += kw + 8.0;
            }
            cy += 118.0;
        }
        SettingsTab::Widgets => {
            draw_section_label(ctx, dwrite, "Layout & Grid", cx, cy, cw, sec);
            cy += 22.0;

            let row_h = 44.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Edit Widgets Mode (Drag & Resize)", [r1[0] + 16.0, r1[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let w_edit_prog = step_toggle(toggle_anim, "w_edit", cfg.widgets.edit_mode, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 11.0, 42.0, 22.0], w_edit_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r1, HitBtn::ToggleWidgetEdit, vp.top, vp.bottom);
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Snap to Grid", [r2[0] + 16.0, r2[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let w_snap_prog = step_toggle(toggle_anim, "w_snap", cfg.widgets.snap_enabled, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 11.0, 42.0, 22.0], w_snap_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r2, HitBtn::ToggleWidgetSnap, vp.top, vp.bottom);
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Grid Snap Size", [r3[0] + 16.0, r3[1] + 13.0, cw * 0.5, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r3, &format!("{} px", cfg.widgets.grid_size), tokens, accent, true);
            push_clipped_hit(hits, r3, HitBtn::CycleGridSize, vp.top, vp.bottom);
            cy += row_h + 18.0;

            draw_section_label(ctx, dwrite, "Add Widget to Desktop", cx, cy, cw * 0.6, sec);
            let active_cnt = cfg.widgets.instances.iter().filter(|w| w.visible).count();
            draw_text(
                ctx,
                dwrite,
                &format!("{active_cnt} active"),
                [cx + cw * 0.6, cy, cw * 0.4 - 4.0, 18.0],
                11.5,
                600,
                accent,
                true,
                false,
            );
            cy += 22.0;

            let kinds = [
                WidgetKind::MediaPlayer,
                WidgetKind::ClockCalendar,
                WidgetKind::TodoNotes,
                WidgetKind::Calculator,
                WidgetKind::AlarmStopwatch,
                WidgetKind::SystemMonitor,
                WidgetKind::Battery,
            ];
            let bw = (cw - 12.0) * 0.5;
            for (i, k) in kinds.iter().enumerate() {
                let col = i % 2;
                let row = i / 2;
                let r = [cx + col as f32 * (bw + 12.0), cy + row as f32 * 58.0, bw, 48.0];
                draw_glass_pill(ctx, r, 12.0, soft_group, card_border, 0.75);
                let icon_box = [r[0] + 10.0, r[1] + 10.0, 28.0, 28.0];
                draw_glass_pill(
                    ctx,
                    icon_box,
                    8.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.14 }],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
                draw_widget_kind_icon(
                    ctx,
                    d2d_factory,
                    *k,
                    [icon_box[0] + 4.0, icon_box[1] + 4.0, 20.0, 20.0],
                    if tokens.dark { pri } else { accent },
                );
                draw_text(
                    ctx,
                    dwrite,
                    k.display_name(),
                    [icon_box[0] + 38.0, r[1] + 15.0, r[2] - 102.0, 18.0],
                    12.6,
                    600,
                    pri,
                    false,
                    false,
                );
                let add_pill = [r[0] + r[2] - 54.0, r[1] + 12.0, 44.0, 24.0];
                draw_glass_pill(
                    ctx,
                    add_pill,
                    7.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.15 }],
                    [accent[0], accent[1], accent[2], 0.32],
                    0.75,
                );
                draw_text_centered(ctx, dwrite, "+ Add", add_pill, 11.2, 600, pri);
                push_clipped_hit(hits, r, HitBtn::AddWidget(*k), vp.top, vp.bottom);
            }
            cy += kinds.len().div_ceil(2) as f32 * 58.0 + 8.0;

            if !cfg.widgets.instances.is_empty() {
                draw_section_label(ctx, dwrite, "Configured Desktop Widgets", cx, cy, cw, sec);
                cy += 22.0;
                let w_row_h = 38.0;
                draw_glass_pill(
                    ctx,
                    [cx, cy, cw, cfg.widgets.instances.len() as f32 * w_row_h],
                    14.0,
                    soft_group,
                    card_border,
                    0.75,
                );
                let total_inst = cfg.widgets.instances.len();
                for (wi, inst) in cfg.widgets.instances.iter().enumerate() {
                    let wr = [cx, cy, cw, w_row_h];
                    if view.highlighted_desktop_widget_id == Some(inst.id.as_str()) {
                        draw_glass_pill(
                            ctx,
                            [wr[0] + 4.0, wr[1] + 3.0, wr[2] - 8.0, wr[3] - 6.0],
                            9.0,
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                            [accent[0], accent[1], accent[2], 0.30],
                            0.75,
                        );
                    }
                    let mon_lbl = if inst.monitor_id.is_empty() {
                        "Primary"
                    } else {
                        inst.monitor_id.as_str()
                    };
                    let lbl = format!("{} ({} - {}x{})", inst.kind.display_name(), mon_lbl, inst.width, inst.height);
                    draw_text(
                        ctx,
                        dwrite,
                        &lbl,
                        [wr[0] + 16.0, wr[1] + 10.0, cw - 134.0, 18.0],
                        12.2,
                        500,
                        if inst.visible { pri } else { sec },
                        false,
                        false,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [wr[0] + cw - 114.0, wr[1] + 7.0, 46.0, 24.0],
                        if inst.visible { "Shown" } else { "Hidden" },
                        HitBtn::ToggleDesktopWidgetVisible { id: inst.id.clone() },
                        tokens,
                        accent,
                        inst.visible,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [wr[0] + cw - 62.0, wr[1] + 7.0, 48.0, 24.0],
                        "Remove",
                        HitBtn::RemoveDesktopWidget { id: inst.id.clone() },
                        tokens,
                        accent,
                        false,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    if wi + 1 < total_inst {
                        draw_hairline_h(ctx, cx + 16.0, cy + w_row_h, cw - 32.0, row_divider);
                    }
                    cy += w_row_h;
                }
                cy += 12.0;
            }
        }
        SettingsTab::ContextMenu => {
            draw_section_label(ctx, dwrite, "Activation & Scope", cx, cy, cw, sec);
            cy += 22.0;
            let row_h = 44.0;
            let tip_h = 34.0;
            draw_glass_pill(
                ctx,
                [cx, cy, cw, row_h * 2.0 + tip_h],
                14.0,
                soft_group,
                card_border,
                0.75,
            );

            let r1 = [cx, cy, cw, row_h];
            draw_text(
                ctx,
                dwrite,
                "Enable Liquid Glass Right-Click Menu",
                [r1[0] + 16.0, r1[1] + 13.0, cw - 92.0, 20.0],
                13.0,
                500,
                pri,
                false,
                false,
            );
            let cm_on_prog = step_toggle(
                toggle_anim,
                "cm_enabled",
                cfg.context_menu.desktop_enabled,
                dt,
                any_anim,
            );
            draw_toggle_switch_animated(
                ctx,
                [r1[0] + cw - 58.0, r1[1] + 11.0, 42.0, 22.0],
                cm_on_prog,
                accent,
                tokens,
            );
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r1, HitBtn::ToggleDesktopContextMenu, vp.top, vp.bottom);
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(
                ctx,
                dwrite,
                "Active Menu Scope",
                [r2[0] + 16.0, r2[1] + 13.0, cw * 0.48, 20.0],
                13.0,
                500,
                pri,
                false,
                false,
            );
            draw_value_pill(
                ctx,
                dwrite,
                r2,
                cfg.context_menu.scope.display_name(),
                tokens,
                accent,
                true,
            );
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r2, HitBtn::CycleContextMenuScope, vp.top, vp.bottom);
            cy += row_h;

            draw_text(
                ctx,
                dwrite,
                "Tip: Hold Shift + Right-Click anywhere to open the classic Windows menu directly.",
                [cx + 16.0, cy + 9.0, cw - 32.0, 18.0],
                11.2,
                400,
                sec,
                false,
                false,
            );
            cy += tip_h + 18.0;

            draw_section_label(ctx, dwrite, "Glass Opacity", cx, cy, cw, sec);
            cy += 22.0;
            let slider_h = 52.0;
            draw_glass_pill(ctx, [cx, cy, cw, slider_h], 14.0, soft_group, card_border, 0.75);
            let (sl_lbl, sl_val, sl_kind) = if cfg.glass.sync_all {
                (
                    "Right-Click Menu Opacity (Synced with Master)",
                    cfg.glass.master,
                    GlassSliderKind::Master,
                )
            } else {
                (
                    "Right-Click Menu Opacity",
                    cfg.glass.context_menu,
                    GlassSliderKind::ContextMenu,
                )
            };
            draw_glass_opacity_slider_row(
                ctx,
                dwrite,
                hits,
                [cx, cy, cw, slider_h],
                sl_lbl,
                sl_val,
                sl_kind,
                tokens,
                accent,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            cy += slider_h + 18.0;

            draw_section_label(ctx, dwrite, "Visible Menu Categories", cx, cy, cw, sec);
            cy += 22.0;
            let cat_rows = [
                (
                    "cm_cat_open",
                    "Open & Launch Actions",
                    "Open, Open With, Run as Administrator, Open in Terminal",
                    cfg.context_menu.show_open_section,
                    HitBtn::ToggleContextMenuOpen,
                ),
                (
                    "cm_cat_clip",
                    "Clipboard & Copy Path",
                    "Cut, Copy, Paste, Copy Path, Undo, Select All",
                    cfg.context_menu.show_clipboard_section,
                    HitBtn::ToggleContextMenuClipboard,
                ),
                (
                    "cm_cat_arch",
                    "Archive & Compression (ZIP)",
                    "Extract Here, Extract to Folder, Compress to ZIP",
                    cfg.context_menu.show_archive_section,
                    HitBtn::ToggleContextMenuArchive,
                ),
                (
                    "cm_cat_manage",
                    "File & Desktop Management",
                    "New Folder/File, Rename, Duplicate, Delete, View, Sort, Properties",
                    cfg.context_menu.show_manage_section,
                    HitBtn::ToggleContextMenuManage,
                ),
                (
                    "cm_cat_window",
                    "App Window Controls",
                    "Always on Top, Maximize/Restore, Minimize, Center, Close Window",
                    cfg.context_menu.show_window_section,
                    HitBtn::ToggleContextMenuWindow,
                ),
                (
                    "cm_cat_tools",
                    "Quick Tools & System Shortcuts",
                    "Screenshot, Clipboard History, Terminal, Task Manager, Display Settings",
                    cfg.context_menu.show_tools_section,
                    HitBtn::ToggleContextMenuTools,
                ),
                (
                    "cm_cat_miniglass",
                    "MiniGlass Actions & Theme Switcher",
                    "Next/Prev Wallpaper, Exclude Wallpaper, Widgets, Themes, Preferences",
                    cfg.context_menu.show_miniglass_section,
                    HitBtn::ToggleContextMenuMiniGlass,
                ),
                (
                    "cm_cat_classic",
                    "Classic Windows Menu Fallback",
                    "Show button at bottom of menu to forward click to Windows native menu",
                    cfg.context_menu.show_classic_fallback,
                    HitBtn::ToggleContextMenuClassicFallback,
                ),
            ];
            let cat_h = 48.0;
            draw_glass_pill(
                ctx,
                [cx, cy, cw, cat_rows.len() as f32 * cat_h],
                14.0,
                soft_group,
                card_border,
                0.75,
            );
            for (idx, (tkey, title, desc, on, btn)) in cat_rows.iter().enumerate() {
                let r = [cx, cy, cw, cat_h];
                if pt_in(cursor_dip, r) {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        10.0,
                        surface_fill(tokens, 0.045),
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_text(
                    ctx,
                    dwrite,
                    title,
                    [r[0] + 16.0, r[1] + 7.5, cw - 92.0, 18.0],
                    12.8,
                    600,
                    pri,
                    false,
                    false,
                );
                draw_text(
                    ctx,
                    dwrite,
                    desc,
                    [r[0] + 16.0, r[1] + 25.5, cw - 92.0, 15.0],
                    10.6,
                    400,
                    sec,
                    false,
                    false,
                );
                let sw_prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
                draw_toggle_switch_animated(
                    ctx,
                    [r[0] + cw - 58.0, r[1] + 13.0, 42.0, 22.0],
                    sw_prog,
                    accent,
                    tokens,
                );
                if idx + 1 < cat_rows.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + cat_h, cw - 32.0, row_divider);
                }
                push_clipped_hit(hits, r, btn.clone(), vp.top, vp.bottom);
                cy += cat_h;
            }
            cy += 14.0;
        }
        SettingsTab::WallpaperOled => {
            draw_section_label(ctx, dwrite, "Wallpaper Pack Source", cx, cy, cw, sec);
            cy += 22.0;

            let pack_modes = [
                ("Auto-Match Theme", WallpaperPackMode::AutoMatchTheme, matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::AutoMatchTheme)),
                ("Theme Pack", WallpaperPackMode::ThemePack(cfg.theme), matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::ThemePack(_))),
                ("Custom Folder", WallpaperPackMode::CustomFolder, matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::CustomFolder)),
            ];
            let seg_w = (cw - 16.0) / 3.0;
            for (i, (lbl, mode, active)) in pack_modes.into_iter().enumerate() {
                let r = [cx + i as f32 * (seg_w + 8.0), cy, seg_w, 34.0];
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    r,
                    lbl,
                    HitBtn::SetWallpaperPackMode(mode),
                    tokens,
                    accent,
                    active,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            cy += 42.0;

            if let WallpaperPackMode::ThemePack(selected_theme) = cfg.wallpaper.pack_mode {
                let themes = ThemeId::all();
                let tw = (cw - 24.0) / 4.0;
                for (i, tid) in themes.into_iter().enumerate() {
                    let r = [cx + i as f32 * (tw + 8.0), cy, tw, 28.0];
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        r,
                        tid.display_name(),
                        HitBtn::SetWallpaperPackMode(WallpaperPackMode::ThemePack(tid)),
                        tokens,
                        accent,
                        tid == selected_theme,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                }
                cy += 36.0;
            }

            let row_h = 42.0;
            let show_folder_row = matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::CustomFolder);
            let card_rows = if show_folder_row { 4.0 } else { 3.0 };
            draw_glass_pill(ctx, [cx, cy, cw, row_h * card_rows], 14.0, soft_group, card_border, 0.75);

            if show_folder_row {
                let folder_lbl = if cfg.wallpaper.folder_path.is_empty() {
                    "Choose Folder...".to_string()
                } else {
                    cfg.wallpaper.folder_path.clone()
                };
                let wf = [cx, cy, cw, row_h];
                draw_text(ctx, dwrite, "Custom Wallpaper Folder", [wf[0] + 16.0, wf[1] + 12.0, cw * 0.44, 20.0], 13.0, 500, pri, false, false);
                draw_value_pill(ctx, dwrite, wf, &folder_lbl, tokens, accent, cfg.wallpaper.folder_path.is_empty());
                draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                push_clipped_hit(hits, wf, HitBtn::PickWallpaperFolder, vp.top, vp.bottom);
                cy += row_h;
            }

            let w_nav = [cx, cy, cw, row_h];
            let cur_wp_lbl = view
                .current_wallpaper_path
                .map(format_wallpaper_label)
                .unwrap_or_else(|| "Browse Active Pack".to_string());
            draw_text(
                ctx,
                dwrite,
                &format!("Active: {cur_wp_lbl}"),
                [w_nav[0] + 16.0, w_nav[1] + 12.0, cw - 300.0, 20.0],
                13.0,
                500,
                pri,
                false,
                true,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [w_nav[0] + cw - 278.0, w_nav[1] + 8.0, 74.0, 26.0],
                "Previous",
                HitBtn::PrevWallpaper,
                tokens,
                accent,
                false,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [w_nav[0] + cw - 198.0, w_nav[1] + 8.0, 66.0, 26.0],
                "Next",
                HitBtn::NextWallpaper,
                tokens,
                accent,
                true,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if let Some(cur_path) = view.current_wallpaper_path {
                let is_vetoed = cfg.wallpaper.is_wallpaper_excluded(cur_path);
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    [w_nav[0] + cw - 126.0, w_nav[1] + 8.0, 112.0, 26.0],
                    if is_vetoed { "Unveto Current" } else { "Veto Current" },
                    HitBtn::ToggleWallpaperVeto(cur_path.to_path_buf()),
                    tokens,
                    accent,
                    is_vetoed,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            cy += row_h;

            let w_sync_tog = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Auto-Sync Online Curated Theme Packs", [w_sync_tog[0] + 16.0, w_sync_tog[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let sync_prog = step_toggle(toggle_anim, "wp_online_sync", cfg.wallpaper.online_sync_enabled, dt, any_anim);
            draw_toggle_switch_animated(ctx, [w_sync_tog[0] + cw - 58.0, w_sync_tog[1] + 10.0, 42.0, 22.0], sync_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, w_sync_tog, HitBtn::ToggleWallpaperOnlineSync, vp.top, vp.bottom);
            cy += row_h;

            let w_sync_btn = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Download Curated Wallpapers Now", [w_sync_btn[0] + 16.0, w_sync_btn[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, w_sync_btn, "Sync Online Pack", tokens, accent, true);
            push_clipped_hit(hits, w_sync_btn, HitBtn::SyncOnlineWallpaperPack, vp.top, vp.bottom);
            cy += row_h + 16.0;

            if !view.wallpaper_paths.is_empty() {
                let total_wp = view.wallpaper_paths.len();
                let in_rot = view
                    .wallpaper_paths
                    .iter()
                    .filter(|p| !cfg.wallpaper.is_wallpaper_excluded(p))
                    .count();
                draw_section_label(
                    ctx,
                    dwrite,
                    &format!("Pack Wallpapers & Rotation Filter ({in_rot}/{total_wp} in rotation)"),
                    cx,
                    cy,
                    cw,
                    sec,
                );
                cy += 22.0;

                let wp_row_h = 36.0;
                draw_glass_pill(
                    ctx,
                    [cx, cy, cw, total_wp as f32 * wp_row_h],
                    14.0,
                    soft_group,
                    card_border,
                    0.75,
                );
                for (wi, wp_path) in view.wallpaper_paths.iter().enumerate() {
                    let wr = [cx, cy, cw, wp_row_h];
                    let is_active = view.current_wallpaper_path == Some(wp_path.as_path());
                    let is_vetoed = cfg.wallpaper.is_wallpaper_excluded(wp_path);
                    if is_active {
                        draw_glass_pill(
                            ctx,
                            [wr[0] + 4.0, wr[1] + 3.0, wr[2] - 8.0, wr[3] - 6.0],
                            9.0,
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                            [accent[0], accent[1], accent[2], 0.28],
                            0.75,
                        );
                    }
                    let label = format_wallpaper_label(wp_path);
                    let mut lbl_col = if is_vetoed { sec } else { pri };
                    if is_vetoed {
                        lbl_col[3] *= 0.65;
                    }
                    draw_text(
                        ctx,
                        dwrite,
                        &label,
                        [wr[0] + 16.0, wr[1] + 9.0, cw - 180.0, 18.0],
                        12.2,
                        if is_active { 600 } else { 500 },
                        lbl_col,
                        false,
                        true,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [wr[0] + cw - 154.0, wr[1] + 6.0, 54.0, 24.0],
                        if is_active { "Active" } else { "Use" },
                        HitBtn::SelectWallpaper(wi),
                        tokens,
                        accent,
                        is_active,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    draw_compact_btn(
                        ctx,
                        dwrite,
                        hits,
                        [wr[0] + cw - 94.0, wr[1] + 6.0, 82.0, 24.0],
                        if is_vetoed { "Vetoed" } else { "In Rotation" },
                        HitBtn::ToggleWallpaperVeto(wp_path.clone()),
                        tokens,
                        accent,
                        !is_vetoed,
                        false,
                        cursor_dip,
                        vp.top,
                        vp.bottom,
                    );
                    if wi + 1 < total_wp {
                        draw_hairline_h(ctx, cx + 16.0, cy + wp_row_h, cw - 32.0, row_divider);
                    }
                    cy += wp_row_h;
                }
                cy += 16.0;
            }

            draw_section_label(ctx, dwrite, "Shader Transition Style", cx, cy, cw, sec);
            cy += 22.0;
            let all_trans = WallpaperTransition::all();
            let tw = (cw - 16.0) / 3.0;
            for (i, tr) in all_trans.into_iter().enumerate() {
                let col = i % 3;
                let row = i / 3;
                let r = [cx + col as f32 * (tw + 8.0), cy + row as f32 * 34.0, tw, 28.0];
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    r,
                    tr.display_name(),
                    HitBtn::SetWallpaperTransition(tr),
                    tokens,
                    accent,
                    cfg.wallpaper.transition == tr,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            cy += 76.0;

            draw_section_label(ctx, dwrite, "Rotation Interval", cx, cy, cw, sec);
            cy += 22.0;
            let cur_secs = cfg.wallpaper.effective_rotate_interval_seconds();
            let intervals = [(30u32, "30s"), (60, "1m"), (300, "5m"), (900, "15m"), (1800, "30m"), (3600, "1h")];
            let iw = (cw - 40.0) / 6.0;
            for (i, (secs, lbl)) in intervals.into_iter().enumerate() {
                let r = [cx + i as f32 * (iw + 8.0), cy, iw, 28.0];
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    r,
                    lbl,
                    HitBtn::SetWallpaperInterval(secs),
                    tokens,
                    accent,
                    cur_secs == secs,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            cy += 38.0;

            draw_section_label(ctx, dwrite, "Transition Duration", cx, cy, cw, sec);
            cy += 22.0;
            let durations = [(450u32, "450ms"), (700, "700ms"), (950, "950ms"), (1400, "1400ms")];
            let dw = (cw - 24.0) / 4.0;
            for (i, (ms, lbl)) in durations.into_iter().enumerate() {
                let r = [cx + i as f32 * (dw + 8.0), cy, dw, 28.0];
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    r,
                    lbl,
                    HitBtn::SetWallpaperTransitionDuration(ms),
                    tokens,
                    accent,
                    cfg.wallpaper.transition_duration_ms == ms,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            cy += 42.0;

            draw_section_label(ctx, dwrite, "OLED Screensaver & Burn-In Protection", cx, cy, cw, sec);
            cy += 22.0;
            let styles = ScreensaverStyle::all();
            let sw_btn = (cw - 16.0) / 3.0;
            for (i, st) in styles.into_iter().enumerate() {
                let r = [cx + i as f32 * (sw_btn + 8.0), cy, sw_btn, 32.0];
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    r,
                    st.display_name(),
                    HitBtn::SetScreensaverStyle(st),
                    tokens,
                    accent,
                    cfg.screensaver.style == st,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            cy += 40.0;

            draw_glass_pill(ctx, [cx, cy, cw, row_h * 6.0], 14.0, soft_group, card_border, 0.75);

            let sd = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Show Date Below Clock", [sd[0] + 16.0, sd[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let sd_prog = step_toggle(toggle_anim, "ss_show_date", cfg.screensaver.show_date, dt, any_anim);
            draw_toggle_switch_animated(ctx, [sd[0] + cw - 58.0, sd[1] + 10.0, 42.0, 22.0], sd_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, sd, HitBtn::ToggleScreensaverShowDate, vp.top, vp.bottom);
            cy += row_h;

            let sa = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Show Animated Seconds Arc", [sa[0] + 16.0, sa[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let sa_prog = step_toggle(toggle_anim, "ss_seconds_arc", cfg.screensaver.show_seconds_arc, dt, any_anim);
            draw_toggle_switch_animated(ctx, [sa[0] + cw - 58.0, sa[1] + 10.0, 42.0, 22.0], sa_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, sa, HitBtn::ToggleScreensaverSecondsArc, vp.top, vp.bottom);
            cy += row_h;

            let s1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "OLED Pixel-Shift Orbit", [s1[0] + 16.0, s1[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let ss_prog = step_toggle(toggle_anim, "ss_pixel_shift", cfg.screensaver.oled_pixel_shift, dt, any_anim);
            draw_toggle_switch_animated(ctx, [s1[0] + cw - 58.0, s1[1] + 10.0, 42.0, 22.0], ss_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, s1, HitBtn::TogglePixelShift, vp.top, vp.bottom);
            cy += row_h;

            let timeout_min = cfg.screensaver.idle_timeout_seconds / 60;
            let timeout_lbl = if timeout_min >= 1 {
                format!("{timeout_min} min")
            } else {
                format!("{} sec", cfg.screensaver.idle_timeout_seconds)
            };
            let s2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Idle Activation Timeout", [s2[0] + 16.0, s2[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, s2, &timeout_lbl, tokens, accent, false);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, s2, HitBtn::CycleSaverTimeout, vp.top, vp.bottom);
            cy += row_h;

            let s3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Peak OLED Luminance", [s3[0] + 16.0, s3[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(
                ctx,
                dwrite,
                s3,
                &format!("{:.0}%", cfg.screensaver.max_brightness * 100.0),
                tokens,
                accent,
                false,
            );
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, s3, HitBtn::CycleSaverBrightness, vp.top, vp.bottom);
            cy += row_h;

            let s4 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "OLED Animated Screensaver", [s4[0] + 16.0, s4[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, s4, "Preview Now", tokens, accent, true);
            push_clipped_hit(hits, s4, HitBtn::PreviewScreensaver, vp.top, vp.bottom);
            cy += row_h + 12.0;
        }
        SettingsTab::Battery => {
            draw_section_label(ctx, dwrite, "Engine & Dock Display", cx, cy, cw, sec);
            cy += 22.0;
            let row_h = 42.0;
            let engine_rows: [(&str, &str, bool, HitBtn); 4] = [
                ("batt_enabled", "Enable Peripheral Batteries Engine", cfg.battery.enabled, HitBtn::ToggleBatteryModule),
                ("batt_hide_empty", "Hide Dock Pill When No Devices Connected", cfg.battery.hide_when_empty, HitBtn::ToggleBatteryHideWhenEmpty),
                ("batt_pct", "Show Percentage Text in Dock", cfg.battery.show_percentage_text, HitBtn::ToggleBatteryShowPct),
                ("batt_compact", "Auto-Compact Dock Pills When Crowded", cfg.battery.auto_compact_when_crowded, HitBtn::ToggleBatteryAutoCompact),
            ];
            let card1_h = engine_rows.len() as f32 * row_h + row_h + 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, card1_h], 14.0, soft_group, card_border, 0.75);
            for (tkey, lbl, on, act) in engine_rows {
                let r = [cx, cy, cw, row_h];
                draw_text(ctx, dwrite, lbl, [r[0] + 16.0, r[1] + 12.0, cw - 92.0, 20.0], 12.8, 500, pri, false, false);
                let prog = step_toggle(toggle_anim, tkey, on, dt, any_anim);
                draw_toggle_switch_animated(ctx, [r[0] + cw - 58.0, r[1] + 10.0, 42.0, 22.0], prog, accent, tokens);
                draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                push_clipped_hit(hits, r, act, vp.top, vp.bottom);
                cy += row_h;
            }
            let poll_r = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Hardware Poll Interval", [poll_r[0] + 16.0, poll_r[1] + 12.0, cw * 0.56, 20.0], 12.8, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, poll_r, &format!("{}s", cfg.battery.poll_interval_secs), tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, poll_r, HitBtn::CycleBatteryPollInterval, vp.top, vp.bottom);
            cy += row_h;

            let btn_w = (cw - 36.0) * 0.5;
            let scan_r = [cx + 12.0, cy + 8.0, btn_w, 30.0];
            let diag_r = [cx + 24.0 + btn_w, cy + 8.0, btn_w, 30.0];
            draw_glass_pill(ctx, scan_r, 8.0, [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }], [accent[0], accent[1], accent[2], 0.36], 0.75);
            draw_text_centered(ctx, dwrite, "Scan Devices Now", scan_r, 11.8, 600, pri);
            push_clipped_hit(hits, scan_r, HitBtn::RefreshBatteryNow, vp.top, vp.bottom);

            draw_glass_pill(ctx, diag_r, 8.0, surface_fill(tokens, 0.08), card_border, 0.75);
            draw_text_centered(ctx, dwrite, "Export Diagnostics", diag_r, 11.8, 600, pri);
            push_clipped_hit(hits, diag_r, HitBtn::ExportBatteryDiagnostics, vp.top, vp.bottom);
            cy += 58.0;

            draw_section_label(ctx, dwrite, "Alerts & Global Thresholds", cx, cy, cw, sec);
            cy += 22.0;
            let card2_h = 6.0 * row_h;
            draw_glass_pill(ctx, [cx, cy, cw, card2_h], 14.0, soft_group, card_border, 0.75);

            // Low battery threshold stepper
            let low_r = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Low Battery Alert Threshold", [low_r[0] + 16.0, low_r[1] + 12.0, cw - 170.0, 20.0], 12.8, 500, pri, false, false);
            draw_compact_btn(ctx, dwrite, hits, [cx + cw - 134.0, cy + 9.0, 28.0, 24.0], "-", HitBtn::AdjustBatteryLowThreshold(-5), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
            draw_text_centered(ctx, dwrite, &format!("{}%", cfg.battery.low_battery_threshold), [cx + cw - 102.0, cy + 9.0, 52.0, 24.0], 12.2, 600, pri);
            draw_compact_btn(ctx, dwrite, hits, [cx + cw - 46.0, cy + 9.0, 28.0, 24.0], "+", HitBtn::AdjustBatteryLowThreshold(5), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            cy += row_h;

            // Critical battery threshold stepper
            let crit_r = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Critical Battery Alert Threshold", [crit_r[0] + 16.0, crit_r[1] + 12.0, cw - 170.0, 20.0], 12.8, 500, pri, false, false);
            draw_compact_btn(ctx, dwrite, hits, [cx + cw - 134.0, cy + 9.0, 28.0, 24.0], "-", HitBtn::AdjustBatteryCriticalThreshold(-2), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
            draw_text_centered(ctx, dwrite, &format!("{}%", cfg.battery.critical_battery_threshold), [cx + cw - 102.0, cy + 9.0, 52.0, 24.0], 12.2, 600, pri);
            draw_compact_btn(ctx, dwrite, hits, [cx + cw - 46.0, cy + 9.0, 28.0, 24.0], "+", HitBtn::AdjustBatteryCriticalThreshold(2), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            cy += row_h;

            let alert_rows: [(&str, &str, bool, HitBtn); 4] = [
                ("batt_vis_alert", "Visual Desktop Toast Alerts", cfg.battery.visual_alert_enabled, HitBtn::ToggleBatteryVisualAlert),
                ("batt_aud_alert", "Gentle Audio Chime on Low/Critical", cfg.battery.audio_alert_enabled, HitBtn::ToggleBatteryAudioAlert),
                ("batt_full_alert", "Alert When Fully Charged (100%)", cfg.battery.full_charge_alert_enabled, HitBtn::ToggleBatteryFullChargeAlert),
                ("batt_defer_fs", "Defer Alerts During Fullscreen Apps/Games", cfg.battery.defer_alerts_in_fullscreen, HitBtn::ToggleBatteryDeferFullscreen),
            ];
            for (idx, (tkey, lbl, on, act)) in alert_rows.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                draw_text(ctx, dwrite, lbl, [r[0] + 16.0, r[1] + 12.0, cw - 92.0, 20.0], 12.8, 500, pri, false, false);
                let prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
                draw_toggle_switch_animated(ctx, [r[0] + cw - 58.0, r[1] + 10.0, 42.0, 22.0], prog, accent, tokens);
                if idx + 1 < alert_rows.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                push_clipped_hit(hits, r, act.clone(), vp.top, vp.bottom);
                cy += row_h;
            }

            cy += 16.0;
            draw_section_label(ctx, dwrite, "Devices (Connected & Saved Overrides)", cx, cy, cw, sec);
            cy += 22.0;

            let mut ordered_devices: Vec<(String, String, Option<&miniglass_core::DeviceBattery>)> =
                Vec::new();
            let mut sorted_live: Vec<&miniglass_core::DeviceBattery> = battery.devices.iter().collect();
            sorted_live.sort_by(|a, b| {
                cfg.battery
                    .device_sort_key(&a.id)
                    .cmp(&cfg.battery.device_sort_key(&b.id))
                    .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            });
            for d in sorted_live {
                ordered_devices.push((d.id.clone(), d.name.clone(), Some(d)));
            }
            let mut offline_ids: Vec<String> = cfg
                .battery
                .device_configs
                .keys()
                .filter(|id| !ordered_devices.iter().any(|(oid, _, _)| oid == *id))
                .cloned()
                .collect();
            offline_ids.sort_by_key(|id| cfg.battery.device_sort_key(id));
            for oid in offline_ids {
                ordered_devices.push((oid.clone(), oid, None));
            }

            if ordered_devices.is_empty() {
                draw_glass_pill(ctx, [cx, cy, cw, 64.0], 14.0, soft_group, card_border, 0.75);
                draw_text_centered(
                    ctx,
                    dwrite,
                    "No wireless peripherals detected yet. Connect a device and click Scan Devices Now.",
                    [cx + 16.0, cy + 12.0, cw - 32.0, 40.0],
                    11.8,
                    400,
                    sec,
                );
                cy += 76.0;
            } else {
                let d_card_h = 98.0;
                for (d_idx, (dev_id, raw_name, live_opt)) in ordered_devices.iter().enumerate() {
                    let dr = [cx, cy, cw, d_card_h];
                    draw_glass_pill(ctx, dr, 13.0, soft_group, card_border, 0.75);
                    let dev_cfg = cfg.battery.device_configs.get(dev_id);
                    let hidden = dev_cfg.is_some_and(|c| c.hidden);
                    let muted = dev_cfg.is_some_and(|c| c.mute_alerts);
                    let custom_name = dev_cfg.and_then(|c| c.custom_name.as_deref()).unwrap_or("");
                    let display_name = cfg.battery.get_device_display_name(dev_id, raw_name);
                    let is_editing = view.editing_battery_device_id == Some(dev_id.as_str());

                    let (dev_type, pct, chg, asleep, status_sub, st_col) = if let Some(live) = live_opt {
                        let (lth, cth) = cfg.battery.get_device_thresholds(dev_id);
                        let col = battery_status_color(live.percentage, live.is_charging, live.is_asleep, lth, cth, tokens, accent, 0.5);
                        (
                            live.device_type,
                            live.percentage,
                            live.is_charging,
                            live.is_asleep,
                            format!("{}% · {}", live.percentage, live.source.display_name()),
                            col,
                        )
                    } else {
                        (
                            miniglass_core::DeviceType::guess_from_name(display_name),
                            0,
                            false,
                            true,
                            "Offline (saved configuration)".to_string(),
                            sec,
                        )
                    };

                    draw_peripheral_icon(ctx, d2d_factory, [cx + 14.0, cy + 14.0, 20.0, 20.0], dev_type, pri);
                    draw_text(ctx, dwrite, display_name, [cx + 42.0, cy + 10.0, cw - 240.0, 18.0], 12.6, 600, pri, false, true);
                    draw_text(ctx, dwrite, &status_sub, [cx + 42.0, cy + 28.0, cw - 240.0, 15.0], 10.2, 400, st_col, false, true);

                    if live_opt.is_some() {
                        let (lth, cth) = cfg.battery.get_device_thresholds(dev_id);
                        draw_battery_meter(ctx, d2d_factory, [cx + cw - 190.0, cy + 16.0, 24.0, 12.0], pct, chg, asleep, lth, cth, tokens, accent, 0.5);
                    }

                    // Order, Visible, Mute pills on top right
                    let up_r = [cx + cw - 154.0, cy + 10.0, 24.0, 22.0];
                    let dn_r = [cx + cw - 126.0, cy + 10.0, 24.0, 22.0];
                    let vis_r = [cx + cw - 98.0, cy + 10.0, 44.0, 22.0];
                    let mute_r = [cx + cw - 50.0, cy + 10.0, 40.0, 22.0];
                    draw_compact_btn(ctx, dwrite, hits, up_r, "▲", HitBtn::MoveBatteryDevice { device_id: dev_id.clone(), delta: -1 }, tokens, accent, false, d_idx == 0, cursor_dip, vp.top, vp.bottom);
                    draw_compact_btn(ctx, dwrite, hits, dn_r, "▼", HitBtn::MoveBatteryDevice { device_id: dev_id.clone(), delta: 1 }, tokens, accent, false, d_idx + 1 >= ordered_devices.len(), cursor_dip, vp.top, vp.bottom);
                    draw_compact_btn(ctx, dwrite, hits, vis_r, if hidden { "Hidden" } else { "Shown" }, HitBtn::ToggleBatteryDeviceHidden { device_id: dev_id.clone() }, tokens, accent, !hidden, false, cursor_dip, vp.top, vp.bottom);
                    draw_compact_btn(ctx, dwrite, hits, mute_r, if muted { "Muted" } else { "Alert" }, HitBtn::ToggleBatteryDeviceMute { device_id: dev_id.clone() }, tokens, accent, !muted, false, cursor_dip, vp.top, vp.bottom);

                    // Bottom row: Inline nickname input + Clear + Low/Crit override pills
                    let name_box = [cx + 14.0, cy + 54.0, (cw - 246.0).max(140.0), 28.0];
                    let name_border = if is_editing { [accent[0], accent[1], accent[2], 0.72] } else { card_border };
                    draw_glass_pill(ctx, name_box, 7.0, surface_fill(tokens, if is_editing { 0.14 } else { 0.06 }), name_border, if is_editing { 1.2 } else { 0.7 });
                    let box_text = if is_editing {
                        format!("{}|", view.editing_battery_name_buf)
                    } else if !custom_name.is_empty() {
                        custom_name.to_string()
                    } else {
                        "Click to set custom name...".to_string()
                    };
                    let box_col = if is_editing || !custom_name.is_empty() { pri } else { sec };
                    draw_text(ctx, dwrite, &box_text, [name_box[0] + 8.0, name_box[1] + 6.0, name_box[2] - 16.0, 16.0], 11.0, 500, box_col, false, true);
                    push_clipped_hit(
                        hits,
                        name_box,
                        HitBtn::StartEditBatteryName {
                            device_id: dev_id.clone(),
                            current_name: custom_name.to_string(),
                        },
                        vp.top,
                        vp.bottom,
                    );

                    let clr_r = [name_box[0] + name_box[2] + 6.0, cy + 56.0, 44.0, 24.0];
                    draw_compact_btn(ctx, dwrite, hits, clr_r, "Clear", HitBtn::ClearBatteryCustomName { device_id: dev_id.clone() }, tokens, accent, false, custom_name.is_empty() && !is_editing, cursor_dip, vp.top, vp.bottom);

                    let low_lbl = match dev_cfg.and_then(|c| c.low_threshold) {
                        Some(v) => format!("Low {v}%"),
                        None => "Low: Glob".to_string(),
                    };
                    let crit_lbl = match dev_cfg.and_then(|c| c.critical_threshold) {
                        Some(v) => format!("Crit {v}%"),
                        None => "Crit: Glob".to_string(),
                    };
                    let low_pill = [cx + cw - 172.0, cy + 56.0, 78.0, 24.0];
                    let crit_pill = [cx + cw - 90.0, cy + 56.0, 78.0, 24.0];
                    draw_compact_btn(ctx, dwrite, hits, low_pill, &low_lbl, HitBtn::CycleBatteryDeviceLow { device_id: dev_id.clone() }, tokens, accent, dev_cfg.and_then(|c| c.low_threshold).is_some(), false, cursor_dip, vp.top, vp.bottom);
                    draw_compact_btn(ctx, dwrite, hits, crit_pill, &crit_lbl, HitBtn::CycleBatteryDeviceCritical { device_id: dev_id.clone() }, tokens, accent, dev_cfg.and_then(|c| c.critical_threshold).is_some(), false, cursor_dip, vp.top, vp.bottom);

                    cy += d_card_h + 10.0;
                }
            }
        }
        SettingsTab::Updates => {
            let mode = if miniglass_updater::is_portable_mode() {
                "Portable ZIP"
            } else {
                "Installed (MSI)"
            };
            let hero_r = [cx, cy, cw, 86.0];
            draw_glass_pill(ctx, hero_r, 14.0, soft_group, card_border, 0.75);
            draw_brand_mark(
                ctx,
                [hero_r[0] + 18.0, hero_r[1] + 23.0, 40.0, 40.0],
                accent,
                tokens.specular,
            );
            draw_text(
                ctx,
                dwrite,
                &format!("MiniGlass Desktop  v{}", env!("CARGO_PKG_VERSION")),
                [hero_r[0] + 72.0, hero_r[1] + 18.0, cw - 92.0, 22.0],
                15.5,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &format!("Distribution: {mode}  -  License: GNU GPL-3.0"),
                [hero_r[0] + 72.0, hero_r[1] + 42.0, cw - 92.0, 18.0],
                12.0,
                500,
                sec,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                "Repository: github.com/jorjanion/MiniGlass",
                [hero_r[0] + 72.0, hero_r[1] + 60.0, cw - 92.0, 16.0],
                11.2,
                400,
                sec,
                false,
                false,
            );
            cy += 104.0;

            draw_section_label(ctx, dwrite, "Background Updates", cx, cy, cw, sec);
            cy += 22.0;

            let row_h = 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 2.0], 14.0, soft_group, card_border, 0.75);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Silent Auto-Update", [r1[0] + 16.0, r1[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let upd_prog = step_toggle(toggle_anim, "upd_enabled", cfg.updater.enabled, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 12.0, 42.0, 22.0], upd_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            push_clipped_hit(hits, r1, HitBtn::ToggleUpdater, vp.top, vp.bottom);
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Defer Restarts in Fullscreen Games", [r2[0] + 16.0, r2[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let def_prog = step_toggle(toggle_anim, "upd_defer", cfg.updater.defer_in_fullscreen, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 12.0, 42.0, 22.0], def_prog, accent, tokens);
            push_clipped_hit(hits, r2, HitBtn::ToggleDeferFullscreen, vp.top, vp.bottom);
            cy += row_h + 18.0;

            let btn_r = [cx, cy, 212.0, 38.0];
            draw_glass_pill(
                ctx,
                btn_r,
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }],
                [accent[0], accent[1], accent[2], 0.36],
                0.8,
            );
            draw_text_centered(ctx, dwrite, "Check for Updates Now", btn_r, 12.8, 600, pri);
            push_clipped_hit(hits, btn_r, HitBtn::CheckUpdatesNow, vp.top, vp.bottom);

            let status_txt = if banner.is_empty() {
                "Updates pause automatically while fullscreen apps run"
            } else {
                banner
            };
            draw_text(
                ctx,
                dwrite,
                status_txt,
                [btn_r[0] + btn_r[2] + 14.0, btn_r[1] + 10.0, cw - btn_r[2] - 14.0, 18.0],
                11.8,
                500,
                sec,
                false,
                false,
            );
            cy += 48.0;
        }
    }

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

fn browse_for_folder(owner: HWND) -> Option<String> {
    unsafe {
        let bi = BROWSEINFOW {
            hwndOwner: owner,
            lpszTitle: w!("Select Wallpaper Folder for MiniGlass"),
            ulFlags: 0x0041, // BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE
            ..Default::default()
        };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const _));
        if ok {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

        // Modules tab fits inside default 920x700 window without scrolling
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
        assert!(win.max_scroll_y <= 1.0, "Modules tab should fit without scrolling, got max_scroll_y={}", win.max_scroll_y);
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
}
