use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::WindowsAndMessaging::{
    IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
};

use miniglass_core::config::{ScreensaverStyle, WallpaperPackMode};
use miniglass_core::{
    AccentMode, BatterySnapshot, CustomDockButton, DockMonitorConfig, DockPosition,
    DockVisibilityMode, DockWidgetConfig, DockWidgetKind, MiniGlassConfig, MonitorInfo, ThemeId,
    ThemeTokens, WallpaperTransition, WidgetKind,
};
use miniglass_render::UiTokens;

use super::SettingsTab;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GlassSliderKind {
    Master,
    Dock,
    Widgets,
    Launcher,
    Popups,
    ContextMenu,
    Settings,
}

#[derive(Debug, Clone)]
pub(super) enum HitBtn {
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

pub(super) const DEFAULT_WIN_W_DIP: f32 = 920.0;
pub(super) const DEFAULT_WIN_H_DIP: f32 = 700.0;
pub(super) const MIN_WIN_W_DIP: f32 = 760.0;
pub(super) const MIN_WIN_H_DIP: f32 = 520.0;
pub(super) const RESIZE_BORDER_DIP: f32 = 8.0;
pub(super) const RESIZE_CORNER_DIP: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ResizeEdge {
    pub(super) left: bool,
    pub(super) right: bool,
    pub(super) top: bool,
    pub(super) bottom: bool,
}

impl ResizeEdge {
    pub(super) fn cursor_code(self) -> u8 {
        match (self.left, self.right, self.top, self.bottom) {
            (true, false, true, false) | (false, true, false, true) => 3, // NWSE
            (false, true, true, false) | (true, false, false, true) => 4, // NESW
            (true, false, false, false) | (false, true, false, false) => 1, // WE
            (false, false, true, false) | (false, false, false, true) => 2, // NS
            _ => 0,
        }
    }
}

pub(super) fn cursor_resource_for_code(code: u8) -> Option<windows::core::PCWSTR> {
    match code {
        1 => Some(IDC_SIZEWE),
        2 => Some(IDC_SIZENS),
        3 => Some(IDC_SIZENWSE),
        4 => Some(IDC_SIZENESW),
        _ => None,
    }
}

pub(super) fn hit_test_resize_edge(dip_x: f32, dip_y: f32, dip_w: f32, dip_h: f32) -> Option<ResizeEdge> {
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

pub(super) fn clamp_settings_size_dip(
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

pub(super) fn compute_resized_rect(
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

pub(super) struct HitZone {
    pub(super) rect: [f32; 4],
    pub(super) btn: HitBtn,
}

pub(super) struct SettingsViewState<'a> {
    pub(super) tab: SettingsTab,
    pub(super) sel_mon: Option<usize>,
    pub(super) banner: &'a str,
    pub(super) autostart: bool,
    pub(super) cursor_dip: Option<[f32; 2]>,
    pub(super) scroll_y: f32,
    pub(super) highlighted_pinned_idx: Option<usize>,
    pub(super) highlighted_dock_widget_id: Option<&'a str>,
    pub(super) highlighted_desktop_widget_id: Option<&'a str>,
    pub(super) editing_battery_device_id: Option<&'a str>,
    pub(super) editing_battery_name_buf: &'a str,
    pub(super) wallpaper_paths: &'a [PathBuf],
    pub(super) current_wallpaper_path: Option<&'a Path>,
}

#[derive(Clone, Copy)]
pub(super) struct ScrollViewport {
    pub(super) top: f32,
    pub(super) bottom: f32,
}

pub(super) struct TabDrawCtx<'a> {
    pub(super) ctx: &'a ID2D1DeviceContext,
    pub(super) dwrite: &'a IDWriteFactory,
    pub(super) d2d_factory: &'a ID2D1Factory1,
    pub(super) cfg: &'a MiniGlassConfig,
    pub(super) monitors: &'a [MonitorInfo],
    pub(super) battery: &'a BatterySnapshot,
    pub(super) tokens: &'a ThemeTokens,
    pub(super) accent: [f32; 4],
    pub(super) view: &'a SettingsViewState<'a>,
    pub(super) vp: ScrollViewport,
    pub(super) cx: f32,
    pub(super) cw: f32,
    pub(super) cy: f32,
    pub(super) dt: f32,
    pub(super) pri: [f32; 4],
    pub(super) sec: [f32; 4],
    pub(super) soft_group: [f32; 4],
    pub(super) card_border: [f32; 4],
    pub(super) row_divider: [f32; 4],
    pub(super) toggle_anim: &'a mut HashMap<&'static str, f32>,
    pub(super) any_anim: &'a mut bool,
    pub(super) hits: &'a mut Vec<HitZone>,
}


pub(super) fn format_wallpaper_label(path: &Path) -> String {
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

pub(super) fn active_dock_monitor_cfg(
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

pub(super) fn mutate_dock_monitor_cfg<F: FnMut(&mut DockMonitorConfig, &[CustomDockButton])>(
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

pub(super) fn sync_custom_buttons_into_monitor(mcfg: &mut DockMonitorConfig, custom_buttons: &[CustomDockButton]) {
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

pub(super) fn next_dock_position(pos: DockPosition) -> DockPosition {
    match pos {
        DockPosition::Bottom => DockPosition::Left,
        DockPosition::Left => DockPosition::Top,
        DockPosition::Top => DockPosition::Right,
        DockPosition::Right => DockPosition::Bottom,
    }
}

pub(super) fn next_dock_visibility(vis: DockVisibilityMode) -> DockVisibilityMode {
    match vis {
        DockVisibilityMode::AlwaysOnTop => DockVisibilityMode::ReserveWorkArea,
        DockVisibilityMode::ReserveWorkArea => DockVisibilityMode::AutoHide,
        DockVisibilityMode::AutoHide => DockVisibilityMode::AlwaysOnTop,
    }
}

pub(super) fn consensus_position(cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Option<DockPosition> {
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

pub(super) fn consensus_visibility(cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Option<DockVisibilityMode> {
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

pub(super) fn pt_in(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

pub(super) fn step_toggle(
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
