pub mod context_menu;
pub mod layout;
pub mod timers_flyout;
pub mod tray_flyout;
pub mod widget_popups;
pub mod widgets_render;
pub mod windows_enum;

use anyhow::Result;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONUP,
};

use miniglass_core::{
    adjust_master_volume, appbar_edge_for_position, current_work_area_for_monitor,
    extract_aumid_from_exec_path, extract_store_app_icon_bgra, get_master_volume,
    query_system_battery_status, remove_all_reserved_appbars, restore_all_work_areas,
    send_media_action, set_power_performance_mode, sync_reserved_appbars_async, AppBarReservation,
    AudioStatus, BatterySnapshot, ConnectivitySnapshot, DockAlarmItem, DockConfig,
    DockMonitorConfig, DockPosition, DockVisibilityMode, DockWidgetConfig, DockWidgetKind,
    DockZone, FullscreenReport, HardwareSnapshot, LyricsService, LyricsState, MediaAction,
    MediaSnapshot, MiniGlassConfig, MonitorInfo, NetworkKind, PinnedApp, PowerAction,
    SystemBatteryStatus, ThemeId, ThemeTokens, WeatherService, WeatherSnapshot, WorldClockEntry,
};
use miniglass_render::d2d_helpers::{
    create_text_format, d2d_color, draw_app_icon_fallback, draw_external_icon,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, battery_status_color, create_bitmap_from_bgra, create_bitmap_from_hicon,
    create_bitmap_from_rgba, draw_battery_meter, draw_bluetooth_icon, draw_charging_bolt_icon,
    draw_ethernet_icon, draw_gear_icon, draw_glass_pill, draw_hairline_h, draw_hairline_v,
    draw_media_glyph, draw_power_icon, draw_speaker_icon, draw_text, draw_text_centered,
    draw_timer_icon, draw_wifi_icon, draw_win11_logo, hairline_color, surface_fill,
    CompositionSurface, GlassMenuTheme, GlassUniforms, MediaGlyph, RenderDevice, SharedBackdrop,
    SpringValue, WindowPlacement,
};

use crate::context_menu::{
    show_dock_app_menu, show_dock_widget_menu, show_general_dock_menu, AppMenuTarget,
    DockContextChoice,
};
use crate::layout::{
    compute_dock_rect, compute_dock_reserve_px, compute_reserved_work_area,
    hover_magnification_factor, DockRect,
};
use crate::timers_flyout::{DockTimerState, TimerInputOutcome};
use crate::tray_flyout::DockTrayFlyout;
use crate::widget_popups::{DockWidgetPopup, PopupOutcome, PopupRenderContext, WidgetPopupKind};
use crate::widgets_render::{
    battery_widget_has_content, draw_battery_pill_h, draw_battery_pill_v, draw_rounded_album_art,
    draw_tray_chevron_icon, draw_weather_pill_h, draw_weather_pill_v, resolve_battery_dock_layout,
};
use crate::windows_enum::{
    activate_or_toggle_window, app_matches_window, close_window, enumerate_open_window_rects,
    enumerate_running_windows, extract_window_hicon, launch_app, RunningWindow,
};

const SHADOW_PAD_DIP: f32 = 10.0;
const CAPSULE_THICK_DIP_H: f32 = 52.0;
const CAPSULE_THICK_DIP_V: f32 = 54.0;
const AUTO_HIDE_LEAVE_DELAY_MS: u64 = 260;
const DRAG_THRESHOLD_DIP: f32 = 6.0;

fn capsule_thick_dip(is_vertical: bool) -> f32 {
    if is_vertical {
        CAPSULE_THICK_DIP_V
    } else {
        CAPSULE_THICK_DIP_H
    }
}

fn surface_thick_dip(is_vertical: bool) -> f32 {
    capsule_thick_dip(is_vertical) + SHADOW_PAD_DIP * 2.0
}

fn surface_cfg(mcfg: &DockMonitorConfig) -> DockMonitorConfig {
    let mut c = mcfg.clone();
    c.edge_margin = (mcfg.edge_margin - SHADOW_PAD_DIP as i32).max(0);
    c
}

fn step_hover(
    weights: &mut HashMap<String, f32>,
    key: &str,
    hovered: bool,
    dt: f32,
    any_anim: &mut bool,
) -> f32 {
    let cur = weights.entry(key.to_string()).or_insert(0.0);
    let target = if hovered { 1.0 } else { 0.0 };
    if (*cur - target).abs() > 0.005 {
        let rate = 1.0 - (-18.0 * dt).exp();
        *cur += (target - *cur) * rate;
        if (*cur - target).abs() <= 0.005 {
            *cur = target;
        } else {
            *any_anim = true;
        }
    } else {
        *cur = target;
    }
    *cur
}

fn step_smooth_val(
    weights: &mut HashMap<String, f32>,
    key: &str,
    target: f32,
    speed: f32,
    dt: f32,
    any_anim: &mut bool,
) -> f32 {
    let cur = weights.entry(key.to_string()).or_insert(target);
    if (*cur - target).abs() > 0.25 {
        let rate = 1.0 - (-speed * dt).exp();
        *cur += (target - *cur) * rate;
        if (*cur - target).abs() <= 0.25 {
            *cur = target;
        } else {
            *any_anim = true;
        }
    } else {
        *cur = target;
    }
    *cur
}

fn pt_in_rect(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[derive(Debug, Clone)]
pub enum DockEvent {
    OpenLauncher(String),
    OpenSettings,
    OpenContextMenu,
    NextMedia,
    PrevMedia,
    PlayPauseMedia,
    VolumeChanged(AudioStatus),
    ReorderPinnedApp {
        from_index: usize,
        to_index: usize,
    },
    MovePinnedAppLeft {
        index: usize,
    },
    MovePinnedAppRight {
        index: usize,
    },
    PinRunningApp {
        name: String,
        exec_path: String,
        args: String,
        icon_path: String,
    },
    UnpinApp {
        id: String,
        index: usize,
    },
    EditPinnedApp {
        id: String,
        index: usize,
    },
    CloseAppWindow {
        hwnd: isize,
    },
    ConfigureDockWidget {
        monitor_id: String,
        widget_id: String,
        kind: DockWidgetKind,
    },
    MoveDockWidgetLeft {
        monitor_id: String,
        widget_id: String,
    },
    MoveDockWidgetRight {
        monitor_id: String,
        widget_id: String,
    },
    SetDockWidgetZone {
        monitor_id: String,
        widget_id: String,
        zone: DockZone,
    },
    HideDockWidget {
        monitor_id: String,
        widget_id: String,
        kind: DockWidgetKind,
    },
    AddDockWidget {
        monitor_id: String,
        kind: DockWidgetKind,
    },
    AddCustomDockButton {
        monitor_id: String,
    },
    UpdateDockAlarms {
        alarms: Vec<DockAlarmItem>,
    },
    ToggleClockSeconds,
    UpdateWorldClocks {
        world_clocks: Vec<WorldClockEntry>,
    },
    ToggleDesktopWidgetsEdit,
    RefreshBattery,
    OpenBatterySettings,
    MoveBatteryDevice {
        device_id: String,
        delta: isize,
    },
    ToggleBatteryDeviceMute {
        device_id: String,
    },
    ToggleBatteryDeviceHidden {
        device_id: String,
    },
    UnhideAllBatteryDevices,
    RefreshConnectivity,
    ScanWifi,
    ToggleWifi(bool),
    ConnectWifi {
        ssid: String,
        profile_name: String,
    },
    DisconnectWifi,
    ToggleBluetooth(bool),
    OpenWindowsNetworkSettings,
    OpenWindowsBluetoothSettings,
    OpenWindowsPowerSettings,
    PowerAction(PowerAction),
}

/// Applies config-mutating `DockEvent`s cleanly to `MiniGlassConfig`.
/// Returns `true` if `cfg` was modified and should be saved/re-synced.
pub fn apply_dock_event(cfg: &mut MiniGlassConfig, event: &DockEvent) -> bool {
    match event {
        DockEvent::ReorderPinnedApp {
            from_index,
            to_index,
        } => cfg.dock.reorder_pinned_app(*from_index, *to_index),
        DockEvent::MovePinnedAppLeft { index } => cfg.dock.move_pinned_app_by(*index, -1),
        DockEvent::MovePinnedAppRight { index } => cfg.dock.move_pinned_app_by(*index, 1),
        DockEvent::PinRunningApp {
            name,
            exec_path,
            args,
            icon_path,
        } => {
            let clean_id = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
                .trim_matches('-')
                .to_string();
            let id = if clean_id.is_empty() {
                format!("pinned-{}", cfg.dock.pinned_apps.len() + 1)
            } else {
                clean_id
            };
            cfg.dock.pin_app(PinnedApp {
                id,
                name: name.clone(),
                exec_path: exec_path.clone(),
                args: args.clone(),
                icon_path: icon_path.clone(),
            })
        }
        DockEvent::UnpinApp { index, .. } => cfg.dock.unpin_app_at(*index).is_some(),
        DockEvent::MoveDockWidgetLeft {
            monitor_id,
            widget_id,
        } => cfg
            .dock
            .config_for_monitor_mut(monitor_id)
            .move_widget(widget_id, -1),
        DockEvent::MoveDockWidgetRight {
            monitor_id,
            widget_id,
        } => cfg
            .dock
            .config_for_monitor_mut(monitor_id)
            .move_widget(widget_id, 1),
        DockEvent::SetDockWidgetZone {
            monitor_id,
            widget_id,
            zone,
        } => {
            if let Some(btn) = cfg.dock.custom_buttons.iter_mut().find(|b| &b.id == widget_id) {
                btn.zone = *zone;
            }
            cfg.dock
                .config_for_monitor_mut(monitor_id)
                .set_widget_zone(widget_id, *zone)
        }
        DockEvent::HideDockWidget {
            monitor_id,
            widget_id,
            kind,
        } => {
            if *kind == DockWidgetKind::CustomButton {
                cfg.dock.custom_buttons.retain(|b| &b.id != widget_id);
                cfg.dock
                    .config_for_monitor_mut(monitor_id)
                    .widgets
                    .retain(|w| &w.id != widget_id);
            } else {
                cfg.dock
                    .config_for_monitor_mut(monitor_id)
                    .set_widget_visible(widget_id, *kind, false);
            }
            true
        }
        DockEvent::AddDockWidget { monitor_id, kind } => {
            let mcfg = cfg.dock.config_for_monitor_mut(monitor_id);
            let cur = mcfg.legacy_flag_visible(*kind);
            mcfg.set_widget_visible(kind.default_id(), *kind, !cur);
            true
        }
        DockEvent::UpdateDockAlarms { alarms } => {
            cfg.dock.alarms = alarms.clone();
            true
        }
        DockEvent::ToggleClockSeconds => {
            cfg.dock.clock_show_seconds = !cfg.dock.clock_show_seconds;
            true
        }
        DockEvent::UpdateWorldClocks { world_clocks } => {
            cfg.dock.world_clocks = world_clocks.clone();
            true
        }
        DockEvent::ToggleDesktopWidgetsEdit => {
            cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
            true
        }
        DockEvent::MoveBatteryDevice { device_id, delta } => {
            let current_ids: Vec<String> = cfg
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
            let mut ids = current_ids;
            if !ids.iter().any(|id| id == device_id) {
                ids.push(device_id.clone());
            }
            cfg.battery.move_device_order(&ids, device_id, *delta)
        }
        DockEvent::ToggleBatteryDeviceMute { device_id } => {
            let entry = cfg.battery.device_configs.entry(device_id.clone()).or_default();
            entry.mute_alerts = !entry.mute_alerts;
            true
        }
        DockEvent::ToggleBatteryDeviceHidden { device_id } => {
            let entry = cfg.battery.device_configs.entry(device_id.clone()).or_default();
            entry.hidden = !entry.hidden;
            true
        }
        DockEvent::UnhideAllBatteryDevices => {
            let mut changed = false;
            for dev_cfg in cfg.battery.device_configs.values_mut() {
                if dev_cfg.hidden {
                    dev_cfg.hidden = false;
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}

#[derive(Debug, Clone)]
struct DockHitZone {
    rect: [f32; 4],
    kind: HitAction,
}

#[derive(Debug, Clone)]
enum HitAction {
    Launcher,
    PinnedApp {
        pinned_index: usize,
        id: String,
        name: String,
        exec: String,
        args: String,
        icon_path: String,
        running_hwnd: Option<isize>,
        is_foreground: bool,
        is_minimized: bool,
    },
    RunningWin {
        hwnd: isize,
        title: String,
        exe_path: String,
        aumid: Option<String>,
    },
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    MediaWidgetZone {
        widget_id: String,
    },
    Weather {
        widget_id: String,
    },
    AlarmsTimers {
        widget_id: String,
    },
    HardwareStats {
        widget_id: String,
    },
    Battery {
        widget_id: String,
    },
    SystemBattery {
        widget_id: String,
    },
    Connectivity {
        widget_id: String,
    },
    VolumeMute {
        widget_id: String,
    },
    Clock {
        widget_id: String,
    },
    TrayOverflow {
        widget_id: String,
    },
    Settings {
        widget_id: String,
    },
    Power {
        widget_id: String,
    },
    CustomButton {
        widget_id: String,
        command: String,
        args: String,
    },
}

#[derive(Debug, Clone)]
struct PinnedDragState {
    from_index: usize,
    current_index: usize,
    start_dip: [f32; 2],
    current_dip: [f32; 2],
    active: bool,
    slot_rects: Vec<[f32; 4]>,
    is_vertical: bool,
}

struct DockMonitorInstance {
    monitor: MonitorInfo,
    surface: CompositionSurface,
    hide_spring: SpringValue,
    hover_spring: SpringValue,
    pos_x_spring: SpringValue,
    pos_y_spring: SpringValue,
    width_spring: SpringValue,
    height_spring: SpringValue,
    leave_started_at: Option<Instant>,
    revealed_by_cursor: bool,
    cursor_local: Option<[f32; 2]>,
    hits: Vec<DockHitZone>,
    icon_cache: HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: HashMap<String, f32>,
    last_length_dip: f32,
    last_rect: Option<DockRect>,
    was_fullscreen_topmost: bool,
    is_topmost: bool,
    drag_state: Option<PinnedDragState>,
    cached_mcfg: DockMonitorConfig,
    last_pinned_slots: Vec<[f32; 4]>,
    backdrop_dirty: bool,
    last_backdrop_rect: [i32; 4],
    last_backdrop_refresh: Instant,
    album_art_bmp: Option<ID2D1Bitmap1>,
    last_album_sig: String,
    app_overlap_blend: f32,
    backdrop_version: u64,
    last_render_hash: u64,
    force_redraw: bool,
    was_internal_animating: bool,
}

fn rect_intersects_dock(win_rect: [i32; 4], dock_rect: DockRect) -> bool {
    let [wl, wt, wr, wb] = win_rect;
    if wr <= wl + 1 || wb <= wt + 1 {
        return false;
    }
    let dl = dock_rect.x;
    let dt = dock_rect.y;
    let dr = dock_rect.x + dock_rect.width;
    let db = dock_rect.y + dock_rect.height;
    wl < dr && wr > dl && wt < db && wb > dt
}

fn rect_shifted_significantly(a: [i32; 4], b: [i32; 4]) -> bool {
    (a[0] - b[0]).abs() > 8
        || (a[1] - b[1]).abs() > 8
        || (a[2] - b[2]).abs() > 8
        || (a[3] - b[3]).abs() > 8
}

fn rect_to_arr(r: windows::Win32::Foundation::RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

fn compute_desired_work_area(
    monitor: &MonitorInfo,
    cfg: &MiniGlassConfig,
    mcfg: &DockMonitorConfig,
) -> Option<windows::Win32::Foundation::RECT> {
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    if cfg.dock.enabled
        && mcfg.enabled
        && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
    {
        Some(compute_reserved_work_area(
            monitor,
            mcfg,
            capsule_thick_dip(is_vertical),
        ))
    } else if cfg.taskbar.hide_native {
        Some(windows::Win32::Foundation::RECT {
            left: monitor.x,
            top: monitor.y,
            right: monitor.x + monitor.width,
            bottom: monitor.y + monitor.height,
        })
    } else {
        None
    }
}

fn point_in_dock_rect(cx: i32, cy: i32, rect: DockRect) -> bool {
    cx >= rect.x && cx <= rect.x + rect.width && cy >= rect.y && cy <= rect.y + rect.height
}

fn update_cursor_hover(
    inst: &mut DockMonitorInstance,
    base_rect: DockRect,
    cursor_screen: Option<[i32; 2]>,
) {
    if let Some([cx, cy]) = cursor_screen {
        if point_in_dock_rect(cx, cy, base_rect) {
            inst.cursor_local = Some([
                (cx - base_rect.x) as f32 / inst.monitor.scale_factor.max(0.5),
                (cy - base_rect.y) as f32 / inst.monitor.scale_factor.max(0.5),
            ]);
            inst.hover_spring.set_target(1.0);
            return;
        }
    }
    if inst.drag_state.as_ref().is_none_or(|d| !d.active) {
        inst.cursor_local = None;
        inst.hover_spring.set_target(0.0);
    }
}

fn compute_should_hide(
    monitor: &MonitorInfo,
    mcfg: &DockMonitorConfig,
    base_rect: DockRect,
    cursor_screen: Option<[i32; 2]>,
    fullscreen_active: bool,
    currently_hidden: bool,
) -> bool {
    if fullscreen_active {
        return true;
    }
    let near_edge = cursor_screen.is_some_and(|[cx, cy]| {
        if !monitor.contains_point(cx, cy) {
            return false;
        }
        let thresh = (20.0 * monitor.scale_factor.max(1.0)).round() as i32;
        match mcfg.position {
            DockPosition::Bottom => cy >= monitor.y + monitor.height - thresh,
            DockPosition::Top => cy <= monitor.y + thresh,
            DockPosition::Left => cx <= monitor.x + thresh,
            DockPosition::Right => cx >= monitor.x + monitor.width - thresh,
        }
    });
    let inside_revealed_dock = !currently_hidden
        && cursor_screen.is_some_and(|[cx, cy]| point_in_dock_rect(cx, cy, base_rect));
    !near_edge && !inside_revealed_dock
}

fn dock_overlap_zone_px(
    monitor: &MonitorInfo,
    mcfg: &DockMonitorConfig,
    base_rect: DockRect,
) -> [i32; 4] {
    let pad = (SHADOW_PAD_DIP * monitor.scale_factor.max(0.5)).round() as i32;
    let mut left = base_rect.x + pad;
    let mut top = base_rect.y + pad;
    let mut right = (base_rect.x + base_rect.width - pad).max(left + 1);
    let mut bottom = (base_rect.y + base_rect.height - pad).max(top + 1);

    match mcfg.position {
        DockPosition::Bottom => bottom = (monitor.y + monitor.height).max(bottom),
        DockPosition::Top => top = monitor.y.min(top),
        DockPosition::Left => left = monitor.x.min(left),
        DockPosition::Right => right = (monitor.x + monitor.width).max(right),
    }

    [left, top, right, bottom]
}

fn rects_intersect(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

fn is_desktop_auto_hide_pinned(
    mcfg: &DockMonitorConfig,
    mon_fullscreen: bool,
    dock_overlapped_by_window: bool,
) -> bool {
    !mon_fullscreen
        && matches!(mcfg.visibility, DockVisibilityMode::AutoHide)
        && mcfg.auto_hide_show_on_desktop
        && !dock_overlapped_by_window
}

pub struct DockController {
    device: Arc<RenderDevice>,
    instances: Vec<DockMonitorInstance>,
    running_windows: Vec<RunningWindow>,
    monitors_with_dock_overlap: HashSet<isize>,
    audio: AudioStatus,
    last_work_area_applied_at: HashMap<String, (Instant, [i32; 4])>,
    last_reservations: Vec<AppBarReservation>,
    any_work_reserved: bool,
    pub active_alarm_label: Option<String>,
    lyrics: LyricsService,
    weather: WeatherService,
    timers: DockTimerState,
    tray_flyout: DockTrayFlyout,
    widget_popup: DockWidgetPopup,
    last_weather: WeatherSnapshot,
    last_lyrics: LyricsState,
    last_system_battery: SystemBatteryStatus,
    last_system_battery_poll: Instant,
    cached_dock_cfg: DockConfig,
    last_menu_theme: GlassMenuTheme,
    widgets_edit_mode: bool,
    outside_mouse_was_down: bool,
    cached_backdrops: Vec<(MonitorInfo, SharedBackdrop)>,
}

impl Drop for DockController {
    fn drop(&mut self) {
        if self.any_work_reserved {
            remove_all_reserved_appbars();
            restore_all_work_areas();
        }
    }
}

impl DockController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            instances: Vec::new(),
            running_windows: Vec::new(),
            monitors_with_dock_overlap: HashSet::new(),
            audio: get_master_volume(),
            last_work_area_applied_at: HashMap::new(),
            last_reservations: Vec::new(),
            any_work_reserved: false,
            active_alarm_label: None,
            lyrics: LyricsService::new(),
            weather: WeatherService::new(),
            timers: DockTimerState::default(),
            tray_flyout: DockTrayFlyout::default(),
            widget_popup: DockWidgetPopup::default(),
            last_weather: WeatherSnapshot::default(),
            last_lyrics: LyricsState::default(),
            last_system_battery: query_system_battery_status(),
            last_system_battery_poll: Instant::now(),
            cached_dock_cfg: DockConfig::default(),
            last_menu_theme: GlassMenuTheme {
                tokens: ThemeTokens::from_preset(ThemeId::LiquidGlass),
                accent: [0.42, 0.72, 1.0, 1.0],
                opacity: 0.84,
            },
            widgets_edit_mode: false,
            outside_mouse_was_down: false,
            cached_backdrops: Vec::new(),
        }
    }

    fn backdrop_for_monitor(&self, monitor_id: &str) -> Option<&SharedBackdrop> {
        self.cached_backdrops
            .iter()
            .find(|(m, _)| m.id == monitor_id)
            .map(|(_, bd)| bd)
    }

    fn backdrop_for_rect(&self, x: i32, y: i32, w: i32, h: i32) -> Option<&SharedBackdrop> {
        let cx = x + w / 2;
        let cy = y + h / 2;
        self.cached_backdrops
            .iter()
            .find(|(m, _)| m.contains_point(cx, cy))
            .or_else(|| self.cached_backdrops.first())
            .map(|(_, bd)| bd)
    }

    pub fn refresh_audio(&mut self) -> bool {
        let next = get_master_volume();
        let changed = (next.volume_percent - self.audio.volume_percent).abs() >= 0.4
            || next.muted != self.audio.muted;
        if changed {
            self.audio = next;
        }
        changed
    }

    fn collect_work_area_updates(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        now: Instant,
    ) -> (
        Vec<AppBarReservation>,
        Vec<windows::Win32::Foundation::RECT>,
        bool,
    ) {
        const REAPPLY_COOLDOWN: Duration = Duration::from_millis(1200);
        self.last_work_area_applied_at
            .retain(|id, _| monitors.iter().any(|m| &m.id == id));

        let mut reservations = Vec::new();
        let mut fallback_rects = Vec::new();
        let mut any_changed = false;
        let mut any_reserved_now = false;
        for m in monitors {
            let mcfg = cfg.dock.config_for_monitor(&m.id);
            let is_reserved = cfg.dock.enabled
                && mcfg.enabled
                && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea);
            if is_reserved {
                any_reserved_now = true;
                let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
                let thick = capsule_thick_dip(is_vertical);
                let reserve_px = compute_dock_reserve_px(m, &mcfg, thick);
                let work_rect = compute_reserved_work_area(m, &mcfg, thick);
                reservations.push(AppBarReservation {
                    monitor_id: m.id.clone(),
                    edge: appbar_edge_for_position(mcfg.position),
                    monitor_rect: windows::Win32::Foundation::RECT {
                        left: m.x,
                        top: m.y,
                        right: m.x + m.width,
                        bottom: m.y + m.height,
                    },
                    reserve_px,
                    work_rect,
                });
            }

            if let Some(desired) = compute_desired_work_area(m, cfg, &mcfg) {
                let desired_arr = rect_to_arr(desired);
                let current_arr = rect_to_arr(current_work_area_for_monitor(m));
                if current_arr != desired_arr {
                    let should_apply = match self.last_work_area_applied_at.get(&m.id) {
                        Some((last_at, last_rect)) => {
                            *last_rect != desired_arr
                                || now.saturating_duration_since(*last_at) >= REAPPLY_COOLDOWN
                        }
                        None => true,
                    };
                    if should_apply {
                        any_changed = true;
                        if !is_reserved {
                            fallback_rects.push(desired);
                        }
                        self.last_work_area_applied_at
                            .insert(m.id.clone(), (now, desired_arr));
                    }
                } else {
                    self.last_work_area_applied_at
                        .insert(m.id.clone(), (now, desired_arr));
                }
            } else {
                self.last_work_area_applied_at.remove(&m.id);
            }
        }
        let had_reserved = self.any_work_reserved;
        self.any_work_reserved = any_reserved_now;
        if had_reserved && !any_reserved_now {
            any_changed = true;
        }
        if reservations != self.last_reservations {
            self.last_reservations = reservations.clone();
            any_changed = true;
        }
        (reservations, fallback_rects, any_changed)
    }

    /// Re-enforces ReserveWorkArea when Windows Explorer or another shell event resets `rcWork`.
    pub fn reconcile_work_areas(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> bool {
        let (reservations, fallback_rects, changed) =
            self.collect_work_area_updates(cfg, monitors, Instant::now());
        if !changed {
            return false;
        }
        sync_reserved_appbars_async(reservations, fallback_rects, cfg.taskbar.hide_native);
        true
    }

    pub fn sync_monitors(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<bool> {
        self.cached_dock_cfg = cfg.dock.clone();
        self.last_menu_theme = GlassMenuTheme {
            tokens: ThemeTokens::from_preset(cfg.theme),
            accent: self.last_menu_theme.accent,
            opacity: cfg.glass.effective_popups(),
        };
        self.widgets_edit_mode = cfg.widgets.edit_mode;
        let (reservations, fallback_rects, changed_work_area) =
            self.collect_work_area_updates(cfg, monitors, Instant::now());

        if !cfg.dock.enabled {
            self.instances.clear();
            self.timers.close_flyout();
            self.tray_flyout.close_flyout();
            if changed_work_area {
                sync_reserved_appbars_async(reservations, fallback_rects, cfg.taskbar.hide_native);
            }
            return Ok(changed_work_area);
        }

        self.instances.retain(|inst| {
            monitors
                .iter()
                .any(|m| m.id == inst.monitor.id && cfg.dock.config_for_monitor(&m.id).enabled)
        });

        for m in monitors {
            let mcfg = cfg.dock.config_for_monitor(&m.id);
            if !mcfg.enabled {
                continue;
            }
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);

            if let Some(existing) = self.instances.iter_mut().find(|i| i.monitor.id == m.id) {
                existing.monitor = m.clone();
                existing.cached_mcfg = mcfg;
                if !existing.was_fullscreen_topmost && !existing.is_topmost {
                    existing.surface.set_topmost(true);
                    existing.is_topmost = true;
                }
                continue;
            }

            let effective_widgets = mcfg.effective_widgets(&cfg.dock.custom_buttons);
            let init_len = compute_dock_length_dip(
                cfg,
                &mcfg,
                &effective_widgets,
                0,
                &MediaSnapshot::default(),
                None,
                &self.last_weather,
                &BatterySnapshot::default(),
                &self.last_system_battery,
                None,
            );
            let scfg = surface_cfg(&mcfg);
            let rect = compute_dock_rect(m, &scfg, init_len, surf_thick, 0.0);
            let mut surface = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassDockWindow",
                &format!("MiniGlass Dock {}", m.id),
                WindowPlacement {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    topmost: true,
                    click_through: false,
                    no_activate: true,
                },
                m.scale_factor,
                None,
            )?;
            // Apply clean wallpaper backdrop BEFORE showing when available; only fall back to GDI capture if absent.
            if let Some(bd) = self
                .backdrop_for_monitor(&m.id)
                .or_else(|| self.backdrop_for_rect(rect.x, rect.y, rect.width, rect.height))
            {
                surface.set_shared_backdrop(bd, rect.x, rect.y, rect.width, rect.height);
            } else if !cfg.wallpaper.enabled {
                surface.refresh_backdrop_blur(2);
            }
            surface.show();

            self.instances.push(DockMonitorInstance {
                monitor: m.clone(),
                surface,
                hide_spring: SpringValue::with_params(0.0, 300.0, 32.0),
                hover_spring: SpringValue::with_params(0.0, 360.0, 32.0),
                pos_x_spring: SpringValue::with_params(rect.x as f32, 300.0, 32.0),
                pos_y_spring: SpringValue::with_params(rect.y as f32, 300.0, 32.0),
                width_spring: SpringValue::with_params(rect.width as f32, 300.0, 32.0),
                height_spring: SpringValue::with_params(rect.height as f32, 300.0, 32.0),
                leave_started_at: None,
                revealed_by_cursor: false,
                cursor_local: None,
                hits: Vec::new(),
                icon_cache: HashMap::new(),
                hover_weights: HashMap::new(),
                last_length_dip: init_len,
                last_rect: Some(rect),
                was_fullscreen_topmost: false,
                is_topmost: true,
                drag_state: None,
                cached_mcfg: mcfg,
                last_pinned_slots: Vec::new(),
                backdrop_dirty: false,
                last_backdrop_rect: [rect.x, rect.y, rect.width, rect.height],
                last_backdrop_refresh: Instant::now(),
                album_art_bmp: None,
                last_album_sig: String::new(),
                app_overlap_blend: 0.0,
                backdrop_version: 0,
                last_render_hash: 0,
                force_redraw: true,
                was_internal_animating: false,
            });
        }

        if changed_work_area {
            sync_reserved_appbars_async(reservations, fallback_rects, cfg.taskbar.hide_native);
        }

        Ok(changed_work_area)
    }

    pub fn refresh_all_backdrops(&mut self, cfg: &MiniGlassConfig) {
        if !cfg.dock.enabled {
            return;
        }
        for inst in &mut self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            if !mcfg.enabled {
                continue;
            }
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);
            let scfg = surface_cfg(&mcfg);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surf_thick,
                0.0,
            );
            inst.surface.refresh_backdrop_blur_rect(
                base_rect.x,
                base_rect.y,
                base_rect.width,
                base_rect.height,
                2,
            );
            inst.backdrop_version = inst.backdrop_version.wrapping_add(1);
            inst.force_redraw = true;
            inst.last_backdrop_rect = [
                base_rect.x,
                base_rect.y,
                base_rect.width,
                base_rect.height,
            ];
            inst.last_backdrop_refresh = Instant::now();
            inst.backdrop_dirty = inst.hide_spring.value > 0.05;
        }
    }

    pub fn collect_overlay_hwnds(&self, out: &mut Vec<HWND>) {
        for inst in &self.instances {
            out.push(inst.surface.hwnd);
        }
        if let Some(h) = self.tray_flyout.hwnd() {
            out.push(h);
        }
        if let Some(h) = self.timers.hwnd() {
            out.push(h);
        }
        if let Some(h) = self.widget_popup.hwnd() {
            out.push(h);
        }
    }

    pub fn apply_shared_backdrop(&mut self, cfg: &MiniGlassConfig, backdrop: &SharedBackdrop) {
        if !cfg.dock.enabled {
            return;
        }
        for inst in &mut self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            if !mcfg.enabled {
                continue;
            }
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);
            let scfg = surface_cfg(&mcfg);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surf_thick,
                0.0,
            );
            inst.surface.set_shared_backdrop(
                backdrop,
                base_rect.x,
                base_rect.y,
                base_rect.width,
                base_rect.height,
            );
            inst.backdrop_version = inst.backdrop_version.wrapping_add(1);
            inst.force_redraw = true;
            inst.last_backdrop_rect = [
                base_rect.x,
                base_rect.y,
                base_rect.width,
                base_rect.height,
            ];
            inst.last_backdrop_refresh = Instant::now();
            inst.backdrop_dirty = inst.hide_spring.value > 0.05;
        }
        self.tray_flyout.apply_shared_backdrop(backdrop);
        self.timers.apply_shared_backdrop(backdrop);
        self.widget_popup.apply_shared_backdrop(backdrop);
    }

    pub fn apply_monitor_backdrops(
        &mut self,
        cfg: &MiniGlassConfig,
        backdrops: &[(MonitorInfo, SharedBackdrop)],
    ) {
        self.cached_backdrops = backdrops.to_vec();
        if !cfg.dock.enabled || backdrops.is_empty() {
            return;
        }
        for inst in &mut self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            if !mcfg.enabled {
                continue;
            }
            let Some((_, bd)) = backdrops.iter().find(|(m, _)| m.id == inst.monitor.id) else {
                continue;
            };
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);
            let scfg = surface_cfg(&mcfg);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surf_thick,
                0.0,
            );
            inst.surface.set_shared_backdrop(
                bd,
                base_rect.x,
                base_rect.y,
                base_rect.width,
                base_rect.height,
            );
            inst.backdrop_version = inst.backdrop_version.wrapping_add(1);
            inst.force_redraw = true;
            inst.last_backdrop_rect = [
                base_rect.x,
                base_rect.y,
                base_rect.width,
                base_rect.height,
            ];
            inst.last_backdrop_refresh = Instant::now();
            inst.backdrop_dirty = inst.hide_spring.value > 0.05;
        }
        if let Some(mon_id) = self.tray_flyout.active_monitor_id() {
            if let Some((_, bd)) = backdrops.iter().find(|(m, _)| m.id == mon_id) {
                self.tray_flyout.apply_shared_backdrop(bd);
            }
        }
        if let Some(mon_id) = self.timers.active_monitor_id() {
            if let Some((_, bd)) = backdrops.iter().find(|(m, _)| m.id == mon_id) {
                self.timers.apply_shared_backdrop(bd);
            }
        }
        if let Some(mon_id) = self.widget_popup.active_monitor_id() {
            if let Some((_, bd)) = backdrops.iter().find(|(m, _)| m.id == mon_id) {
                self.widget_popup.apply_shared_backdrop(bd);
            }
        }
    }

    pub fn active_popup_monitor_id(&self) -> Option<&str> {
        self.timers
            .active_monitor_id()
            .or_else(|| self.tray_flyout.active_monitor_id())
            .or_else(|| self.widget_popup.active_monitor_id())
    }

    pub fn has_active_popup(&self) -> bool {
        self.active_popup_monitor_id().is_some()
    }

    pub fn is_connectivity_popup_open(&self) -> bool {
        self.widget_popup.open_kind() == Some(WidgetPopupKind::Connectivity)
    }

    pub fn is_system_battery_popup_open(&self) -> bool {
        self.widget_popup.open_kind() == Some(WidgetPopupKind::SystemBattery)
    }

    pub fn is_power_popup_open(&self) -> bool {
        self.widget_popup.open_kind() == Some(WidgetPopupKind::Power)
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.instances
            .iter()
            .any(|inst| inst.surface.hwnd.0 as isize == hwnd_raw)
            || self.timers.owns_hwnd(hwnd_raw)
            || self.tray_flyout.owns_hwnd(hwnd_raw)
            || self.widget_popup.owns_hwnd(hwnd_raw)
    }

    pub fn handle_flyout_deactivate(&mut self, hwnd_raw: isize) {
        let mouse_down_on_dock = unsafe {
            (GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0)
                && {
                    let mut pt = POINT::default();
                    GetCursorPos(&mut pt).is_ok()
                        && self
                            .instances
                            .iter()
                            .filter_map(|inst| inst.last_rect)
                            .any(|r| point_in_dock_rect(pt.x, pt.y, r))
                }
        };
        if mouse_down_on_dock {
            return;
        }
        self.tray_flyout.handle_deactivate(hwnd_raw);
        self.timers.handle_deactivate(hwnd_raw);
        self.widget_popup.handle_deactivate(hwnd_raw);
    }

    pub fn close_all_popups(&mut self) {
        if self.tray_flyout.is_open_active() {
            self.tray_flyout.close_flyout();
        }
        if self.timers.is_open_active() {
            self.timers.close_flyout();
        }
        if self.widget_popup.is_open_active() {
            self.widget_popup.close_popup();
        }
    }

    pub fn poll_outside_dismiss(&mut self) -> bool {
        let any_active = self.tray_flyout.is_open_active()
            || self.timers.is_open_active()
            || self.widget_popup.is_open_active();
        if !any_active {
            self.outside_mouse_was_down = false;
            return false;
        }

        let mut dismissed = false;
        let mouse_down_on_dock = unsafe {
            (GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0)
                && {
                    let mut pt = POINT::default();
                    GetCursorPos(&mut pt).is_ok()
                        && self
                            .instances
                            .iter()
                            .filter_map(|inst| inst.last_rect)
                            .any(|r| point_in_dock_rect(pt.x, pt.y, r))
                }
        };
        if !mouse_down_on_dock {
            if self.tray_flyout.take_deactivated() {
                self.tray_flyout.close_flyout();
                dismissed = true;
            }
            if self.timers.take_deactivated() {
                self.timers.close_flyout();
                dismissed = true;
            }
            if self.widget_popup.take_deactivated() {
                self.widget_popup.close_popup();
                dismissed = true;
            }
        }
        if dismissed {
            return true;
        }

        if self.tray_flyout.is_menu_open() {
            self.outside_mouse_was_down = false;
            return false;
        }

        let active_elapsed = if self.tray_flyout.is_open_active() {
            self.tray_flyout.opened_elapsed()
        } else if self.timers.is_open_active() {
            self.timers.opened_elapsed()
        } else {
            self.widget_popup.opened_elapsed()
        };
        if active_elapsed < Duration::from_millis(140) {
            self.outside_mouse_was_down = false;
            return false;
        }

        let down = unsafe {
            GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
        };
        let mut closed_on_click = false;
        if down && !self.outside_mouse_was_down {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt).is_ok() } {
                let in_popup = [
                    self.tray_flyout.window_rect(),
                    self.timers.window_rect(),
                    self.widget_popup.window_rect(),
                ]
                .into_iter()
                .flatten()
                .any(|r| pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom);

                let in_dock = self
                    .instances
                    .iter()
                    .filter_map(|inst| inst.last_rect)
                    .any(|r| point_in_dock_rect(pt.x, pt.y, r));

                if !in_popup && !in_dock {
                    self.close_all_popups();
                    closed_on_click = true;
                }
            }
        }
        self.outside_mouse_was_down = down;
        closed_on_click
    }

    pub fn handle_flyout_key(&mut self, hwnd_raw: isize, vk: u16) -> (bool, Vec<DockEvent>) {
        if self.tray_flyout.handle_key(hwnd_raw, vk) || self.widget_popup.handle_key(hwnd_raw, vk) {
            return (true, Vec::new());
        }
        match self.timers.handle_key(hwnd_raw, vk) {
            TimerInputOutcome::Ignored => (false, Vec::new()),
            TimerInputOutcome::Handled => (true, Vec::new()),
            TimerInputOutcome::AlarmsUpdated(alarms) => {
                (true, vec![DockEvent::UpdateDockAlarms { alarms }])
            }
        }
    }

    pub fn handle_flyout_char(&mut self, hwnd_raw: isize, ch: char) -> (bool, Vec<DockEvent>) {
        match self.timers.handle_char(hwnd_raw, ch) {
            TimerInputOutcome::Ignored => (false, Vec::new()),
            TimerInputOutcome::Handled => (true, Vec::new()),
            TimerInputOutcome::AlarmsUpdated(alarms) => {
                (true, vec![DockEvent::UpdateDockAlarms { alarms }])
            }
        }
    }

    pub fn has_auto_hide(&self, cfg: &MiniGlassConfig) -> bool {
        cfg.dock.enabled
            && self.instances.iter().any(|inst| {
                matches!(
                    cfg.dock.config_for_monitor(&inst.monitor.id).visibility,
                    DockVisibilityMode::AutoHide
                )
            })
    }

    pub fn has_active_hover(&self) -> bool {
        self.instances.iter().any(|inst| {
            inst.hover_spring.target > 0.5
                || inst.drag_state.as_ref().is_some_and(|d| d.active)
        })
    }

    pub fn needs_cursor_poll(&self, cfg: &MiniGlassConfig) -> bool {
        self.has_auto_hide(cfg)
            || self.has_active_hover()
            || self.timers.is_visible()
            || self.tray_flyout.is_visible()
            || self.widget_popup.is_visible()
            || self
                .instances
                .iter()
                .any(|inst| inst.hide_spring.target > 0.5 || inst.leave_started_at.is_some())
    }

    pub fn needs_desktop_window_poll(&self, cfg: &MiniGlassConfig) -> bool {
        cfg.dock.enabled
            && self.instances.iter().any(|inst| {
                let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
                matches!(mcfg.visibility, DockVisibilityMode::AutoHide)
                    && mcfg.auto_hide_show_on_desktop
            })
    }

    pub fn refresh_desktop_window_presence(&mut self, cfg: &MiniGlassConfig) -> bool {
        if !self.needs_desktop_window_poll(cfg) {
            if self.monitors_with_dock_overlap.is_empty() {
                return false;
            }
            self.monitors_with_dock_overlap.clear();
            return false;
        }
        let open_rects = enumerate_open_window_rects();
        let mut next = HashSet::new();
        for inst in &self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            if !matches!(mcfg.visibility, DockVisibilityMode::AutoHide)
                || !mcfg.auto_hide_show_on_desktop
            {
                continue;
            }
            let scfg = surface_cfg(&mcfg);
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surface_thick_dip(is_vertical),
                0.0,
            );
            let zone = dock_overlap_zone_px(&inst.monitor, &mcfg, base_rect);
            if open_rects.iter().any(|&wr| rects_intersect(zone, wr)) {
                next.insert(inst.monitor.hmonitor_raw);
            }
        }
        if next != self.monitors_with_dock_overlap {
            self.monitors_with_dock_overlap = next;
            true
        } else {
            false
        }
    }

    pub fn poll_cursor_state_changed(
        &self,
        cfg: &MiniGlassConfig,
        cursor_screen: Option<[i32; 2]>,
        fullscreen: &FullscreenReport,
    ) -> bool {
        if !cfg.dock.enabled {
            return false;
        }
        let popup_mon = self.active_popup_monitor_id();
        for inst in &self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            let scfg = surface_cfg(&mcfg);
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surface_thick_dip(is_vertical),
                0.0,
            );
            let mon_fullscreen = fullscreen.is_fullscreen_on_monitor(inst.monitor.hmonitor_raw);
            let was_hiding = inst.hide_spring.target > 0.5;
            let popup_pinned = !mon_fullscreen && popup_mon == Some(inst.monitor.id.as_str());
            let desktop_pinned = is_desktop_auto_hide_pinned(
                &mcfg,
                mon_fullscreen,
                self.monitors_with_dock_overlap
                    .contains(&inst.monitor.hmonitor_raw),
            );
            if matches!(mcfg.visibility, DockVisibilityMode::AutoHide) || mon_fullscreen {
                let should_hide = if popup_pinned || desktop_pinned {
                    false
                } else {
                    compute_should_hide(
                        &inst.monitor,
                        &mcfg,
                        base_rect,
                        cursor_screen,
                        mon_fullscreen,
                        was_hiding,
                    )
                };
                if mon_fullscreen || !inst.revealed_by_cursor {
                    if should_hide != was_hiding {
                        return true;
                    }
                } else if should_hide != was_hiding {
                    if !should_hide {
                        return true;
                    }
                    if inst.leave_started_at.is_none_or(|t| {
                        t.elapsed() >= Duration::from_millis(AUTO_HIDE_LEAVE_DELAY_MS)
                    }) {
                        return true;
                    }
                } else if inst.leave_started_at.is_some() && !should_hide {
                    return true;
                }
            } else if was_hiding || inst.leave_started_at.is_some() {
                return true;
            }
            if inst.hover_spring.target > 0.5 && inst.drag_state.as_ref().is_none_or(|d| !d.active)
            {
                let inside_dock =
                    cursor_screen.is_some_and(|[cx, cy]| point_in_dock_rect(cx, cy, base_rect));
                if !inside_dock {
                    return true;
                }
            }
        }
        false
    }

    pub fn refresh_running_windows(&mut self) -> bool {
        let next = enumerate_running_windows();
        let changed = next.len() != self.running_windows.len()
            || next.iter().zip(&self.running_windows).any(|(a, b)| {
                a.hwnd_raw != b.hwnd_raw
                    || a.is_foreground != b.is_foreground
                    || a.is_minimized != b.is_minimized
                    || a.title != b.title
                    || a.rect != b.rect
            });
        self.running_windows = next;
        let active_keys: HashSet<String> = self
            .running_windows
            .iter()
            .map(|w| format!("hwnd:{}", w.hwnd_raw))
            .collect();
        for inst in &mut self.instances {
            inst.icon_cache
                .retain(|k, _| !k.starts_with("hwnd:") || active_keys.contains(k));
            inst.hover_weights.retain(|k, _| {
                let raw_key = k.strip_prefix("sc:").unwrap_or(k.as_str());
                !raw_key.starts_with("hwnd:") || active_keys.contains(raw_key)
            });
        }
        changed
    }

    pub fn handle_mouse_input(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
        wheel_delta: i16,
    ) -> Vec<DockEvent> {
        let mut out = Vec::new();
        if self.timers.owns_hwnd(hwnd_raw) {
            if let Some(updated_alarms) =
                self.timers
                    .handle_mouse(hwnd_raw, msg, x_px, y_px, wheel_delta)
            {
                out.push(DockEvent::UpdateDockAlarms {
                    alarms: updated_alarms,
                });
            }
            return out;
        }
        if self.tray_flyout.owns_hwnd(hwnd_raw) {
            let _ = self.tray_flyout.handle_mouse(
                hwnd_raw,
                msg,
                x_px,
                y_px,
                wheel_delta,
                &self.device,
                &self.last_menu_theme,
            );
            return out;
        }
        if self.widget_popup.owns_hwnd(hwnd_raw) {
            match self.widget_popup.handle_mouse(
                hwnd_raw,
                msg,
                x_px,
                y_px,
                wheel_delta,
                &self.cached_dock_cfg,
            ) {
                PopupOutcome::None => {}
                PopupOutcome::VolumeChanged(st) => {
                    self.audio = st;
                    out.push(DockEvent::VolumeChanged(st));
                }
                PopupOutcome::ToggleClockSeconds => {
                    out.push(DockEvent::ToggleClockSeconds);
                }
                PopupOutcome::UpdateWorldClocks(world_clocks) => {
                    out.push(DockEvent::UpdateWorldClocks { world_clocks });
                }
                PopupOutcome::RefreshWeather => {
                    self.weather.force_refresh(
                        &self.cached_dock_cfg.weather_city,
                        self.cached_dock_cfg.weather_fahrenheit,
                    );
                }
                PopupOutcome::MediaAction(MediaAction::Next) => {
                    out.push(DockEvent::NextMedia);
                }
                PopupOutcome::MediaAction(MediaAction::Previous) => {
                    out.push(DockEvent::PrevMedia);
                }
                PopupOutcome::MediaAction(MediaAction::PlayPause) => {
                    out.push(DockEvent::PlayPauseMedia);
                }
                PopupOutcome::RefreshBattery => {
                    out.push(DockEvent::RefreshBattery);
                }
                PopupOutcome::OpenBatterySettings => {
                    out.push(DockEvent::OpenBatterySettings);
                }
                PopupOutcome::MoveBatteryDevice { device_id, delta } => {
                    out.push(DockEvent::MoveBatteryDevice { device_id, delta });
                }
                PopupOutcome::ToggleBatteryDeviceMute { device_id } => {
                    out.push(DockEvent::ToggleBatteryDeviceMute { device_id });
                }
                PopupOutcome::ToggleBatteryDeviceHidden { device_id } => {
                    out.push(DockEvent::ToggleBatteryDeviceHidden { device_id });
                }
                PopupOutcome::UnhideAllBatteryDevices => {
                    out.push(DockEvent::UnhideAllBatteryDevices);
                }
                PopupOutcome::SetPowerPerformanceMode(mode) => {
                    let _ = set_power_performance_mode(mode);
                    self.last_system_battery = query_system_battery_status();
                    self.last_system_battery_poll = Instant::now();
                }
                PopupOutcome::OpenWindowsPowerSettings => {
                    out.push(DockEvent::OpenWindowsPowerSettings);
                }
                PopupOutcome::RefreshConnectivity => {
                    out.push(DockEvent::RefreshConnectivity);
                }
                PopupOutcome::ScanWifi => {
                    out.push(DockEvent::ScanWifi);
                }
                PopupOutcome::ToggleWifi(enabled) => {
                    out.push(DockEvent::ToggleWifi(enabled));
                }
                PopupOutcome::ConnectWifi { ssid, profile_name } => {
                    out.push(DockEvent::ConnectWifi { ssid, profile_name });
                }
                PopupOutcome::DisconnectWifi => {
                    out.push(DockEvent::DisconnectWifi);
                }
                PopupOutcome::ToggleBluetooth(enabled) => {
                    out.push(DockEvent::ToggleBluetooth(enabled));
                }
                PopupOutcome::OpenWindowsNetworkSettings => {
                    out.push(DockEvent::OpenWindowsNetworkSettings);
                }
                PopupOutcome::OpenWindowsBluetoothSettings => {
                    out.push(DockEvent::OpenWindowsBluetoothSettings);
                }
                PopupOutcome::PowerAction(action) => {
                    out.push(DockEvent::PowerAction(action));
                }
            }
            return out;
        }

        let pinned_count = self.cached_dock_cfg.pinned_apps.len();
        let tray_active = self.tray_flyout.is_open_active();
        let timers_active = self.timers.is_open_active();
        let popup_kind_active = self.widget_popup.open_kind();
        let mut dismiss_active_popup = false;
        let mut toggle_flyout_req: Option<(MonitorInfo, DockPosition, DockRect, f32, f32)> = None;
        let mut toggle_tray_flyout_req: Option<(MonitorInfo, DockPosition, DockRect, f32, f32)> =
            None;
        let mut toggle_widget_popup_req: Option<(
            WidgetPopupKind,
            MonitorInfo,
            DockPosition,
            DockRect,
            f32,
            f32,
        )> = None;

        for inst in &mut self.instances {
            if inst.surface.hwnd.0 as isize != hwnd_raw {
                continue;
            }
            if msg == WM_MOUSEWHEEL {
                let delta = (wheel_delta as f32 / 120.0) * 4.0;
                let st = adjust_master_volume(delta);
                self.audio = st;
                out.push(DockEvent::VolumeChanged(st));
                continue;
            }

            let dip_x = x_px as f32 / inst.monitor.scale_factor.max(0.5);
            let dip_y = y_px as f32 / inst.monitor.scale_factor.max(0.5);
            inst.cursor_local = Some([dip_x, dip_y]);
            inst.hover_spring.set_target(1.0);

            if (msg == WM_LBUTTONDOWN || msg == WM_RBUTTONUP)
                && (tray_active || timers_active || popup_kind_active.is_some())
            {
                let hit_kind = inst
                    .hits
                    .iter()
                    .rev()
                    .find(|h| pt_in_rect(Some([dip_x, dip_y]), h.rect))
                    .map(|h| &h.kind);
                let keeps_same_toggle = msg == WM_LBUTTONDOWN
                    && match hit_kind {
                        Some(HitAction::TrayOverflow { .. }) => tray_active,
                        Some(HitAction::AlarmsTimers { .. }) => timers_active,
                        Some(HitAction::MediaWidgetZone { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Media)
                        }
                        Some(HitAction::Weather { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Weather)
                        }
                        Some(HitAction::HardwareStats { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::System)
                        }
                        Some(HitAction::Battery { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Battery)
                        }
                        Some(HitAction::SystemBattery { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::SystemBattery)
                        }
                        Some(HitAction::Connectivity { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Connectivity)
                        }
                        Some(HitAction::Power { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Power)
                        }
                        Some(HitAction::VolumeMute { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Volume)
                        }
                        Some(HitAction::Clock { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Clock)
                        }
                        _ => false,
                    };
                if !keeps_same_toggle {
                    dismiss_active_popup = true;
                }
            }

            if msg == WM_LBUTTONDOWN {
                if let Some(hit) = inst
                    .hits
                    .iter()
                    .rev()
                    .find(|h| pt_in_rect(Some([dip_x, dip_y]), h.rect))
                {
                    if let HitAction::PinnedApp { pinned_index, .. } = hit.kind {
                        let is_vertical = matches!(
                            inst.cached_mcfg.position,
                            DockPosition::Left | DockPosition::Right
                        );
                        inst.drag_state = Some(PinnedDragState {
                            from_index: pinned_index,
                            current_index: pinned_index,
                            start_dip: [dip_x, dip_y],
                            current_dip: [dip_x, dip_y],
                            active: false,
                            slot_rects: inst.last_pinned_slots.clone(),
                            is_vertical,
                        });
                        unsafe {
                            SetCapture(inst.surface.hwnd);
                        }
                    }
                }
            } else if msg == WM_MOUSEMOVE {
                inst.hide_spring.set_target(0.0);
                inst.leave_started_at = None;
                if let Some(ds) = inst.drag_state.as_mut() {
                    ds.current_dip = [dip_x, dip_y];
                    let dist = ((dip_x - ds.start_dip[0]).powi(2)
                        + (dip_y - ds.start_dip[1]).powi(2))
                    .sqrt();
                    if !ds.active && dist >= DRAG_THRESHOLD_DIP {
                        ds.active = true;
                    }
                    if ds.active && !ds.slot_rects.is_empty() {
                        let mut best_idx = ds.current_index;
                        let mut best_dist = f32::MAX;
                        for (idx, r) in ds.slot_rects.iter().enumerate() {
                            let center = if ds.is_vertical {
                                r[1] + r[3] * 0.5
                            } else {
                                r[0] + r[2] * 0.5
                            };
                            let coord = if ds.is_vertical { dip_y } else { dip_x };
                            let d = (coord - center).abs();
                            if d < best_dist {
                                best_dist = d;
                                best_idx = idx;
                            }
                        }
                        ds.current_index = best_idx;
                    }
                }
            } else if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
                if let Some(ds) = inst.drag_state.take() {
                    if msg == WM_LBUTTONUP {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    if ds.active {
                        if ds.from_index != ds.current_index {
                            out.push(DockEvent::ReorderPinnedApp {
                                from_index: ds.from_index,
                                to_index: ds.current_index,
                            });
                        }
                        continue;
                    }
                }
                if msg == WM_CAPTURECHANGED {
                    continue;
                }

                if let Some(h) = inst
                    .hits
                    .iter()
                    .rev()
                    .find(|h| pt_in_rect(Some([dip_x, dip_y]), h.rect))
                {
                    match &h.kind {
                        HitAction::Launcher => {
                            out.push(DockEvent::OpenLauncher(inst.monitor.id.clone()));
                        }
                        HitAction::PinnedApp {
                            exec,
                            args,
                            running_hwnd,
                            ..
                        } => {
                            if exec == "miniglass://settings" {
                                out.push(DockEvent::OpenSettings);
                            } else if let Some(hwnd) = running_hwnd {
                                activate_or_toggle_window(*hwnd);
                            } else {
                                launch_app(exec, args);
                            }
                        }
                        HitAction::RunningWin { hwnd, .. } => {
                            activate_or_toggle_window(*hwnd);
                        }
                        HitAction::MediaPrev => {
                            send_media_action(MediaAction::Previous);
                            out.push(DockEvent::PrevMedia);
                        }
                        HitAction::MediaPlayPause => {
                            send_media_action(MediaAction::PlayPause);
                            out.push(DockEvent::PlayPauseMedia);
                        }
                        HitAction::MediaNext => {
                            send_media_action(MediaAction::Next);
                            out.push(DockEvent::NextMedia);
                        }
                        HitAction::MediaWidgetZone { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Media,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::Weather { .. } => {
                            self.weather.force_refresh(
                                &self.cached_dock_cfg.weather_city,
                                self.cached_dock_cfg.weather_fahrenheit,
                            );
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Weather,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::AlarmsTimers { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_flyout_req = Some((
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::HardwareStats { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::System,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::Battery { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Battery,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::SystemBattery { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::SystemBattery,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::Connectivity { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Connectivity,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::Clock { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Clock,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::VolumeMute { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Volume,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::TrayOverflow { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_tray_flyout_req = Some((
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::Settings { .. } => {
                            out.push(DockEvent::OpenSettings);
                        }
                        HitAction::Power { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Power,
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::CustomButton { command, args, .. } => {
                            if command == "miniglass://settings" {
                                out.push(DockEvent::OpenSettings);
                            } else if command == "miniglass://launcher" {
                                out.push(DockEvent::OpenLauncher(inst.monitor.id.clone()));
                            } else if !command.trim().is_empty() {
                                launch_app(command, args);
                            }
                        }
                    }
                }
            } else if msg == WM_RBUTTONUP {
                let hit = inst
                    .hits
                    .iter()
                    .rev()
                    .find(|h| pt_in_rect(Some([dip_x, dip_y]), h.rect))
                    .cloned();
                let mon_id = inst.monitor.id.clone();
                let mcfg = &inst.cached_mcfg;

                match hit.map(|h| h.kind) {
                    Some(HitAction::PinnedApp {
                        pinned_index,
                        id,
                        name,
                        exec,
                        args,
                        icon_path,
                        running_hwnd,
                        is_foreground,
                        is_minimized,
                    }) => {
                        let target = AppMenuTarget {
                            is_pinned: true,
                            pinned_index: Some(pinned_index),
                            pinned_count,
                            id: id.clone(),
                            name,
                            exec_path: exec.clone(),
                            args: args.clone(),
                            icon_path,
                            running_hwnd,
                            is_foreground,
                            is_minimized,
                        };
                        if let Some(choice) =
                            show_dock_app_menu(&self.device, &self.last_menu_theme, &target)
                        {
                            match choice {
                                DockContextChoice::LaunchOrFocusApp => {
                                    if exec == "miniglass://settings" {
                                        out.push(DockEvent::OpenSettings);
                                    } else if let Some(rh) = running_hwnd {
                                        activate_or_toggle_window(rh);
                                    } else {
                                        launch_app(&exec, &args);
                                    }
                                }
                                DockContextChoice::UnpinApp => {
                                    out.push(DockEvent::UnpinApp {
                                        id,
                                        index: pinned_index,
                                    });
                                }
                                DockContextChoice::MoveAppLeft => {
                                    out.push(DockEvent::MovePinnedAppLeft {
                                        index: pinned_index,
                                    });
                                }
                                DockContextChoice::MoveAppRight => {
                                    out.push(DockEvent::MovePinnedAppRight {
                                        index: pinned_index,
                                    });
                                }
                                DockContextChoice::EditApp => {
                                    out.push(DockEvent::EditPinnedApp {
                                        id,
                                        index: pinned_index,
                                    });
                                }
                                DockContextChoice::CloseAppWindow => {
                                    if let Some(rh) = running_hwnd {
                                        close_window(rh);
                                        out.push(DockEvent::CloseAppWindow { hwnd: rh });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(HitAction::RunningWin {
                        hwnd: rh,
                        title,
                        exe_path,
                        aumid,
                    }) => {
                        let base_stem = std::path::Path::new(&exe_path)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let clean_title = title
                            .split(" - ")
                            .next()
                            .unwrap_or(&title)
                            .trim()
                            .to_string();
                        let is_generic_host = base_stem.is_empty()
                            || base_stem.eq_ignore_ascii_case("ApplicationFrameHost")
                            || base_stem.eq_ignore_ascii_case("WWAHost")
                            || base_stem.to_ascii_lowercase().ends_with(".root");
                        let app_name = if (aumid.is_some() || is_generic_host) && !clean_title.is_empty()
                        {
                            clean_title
                        } else if !base_stem.is_empty() {
                            base_stem
                        } else {
                            title.clone()
                        };
                        let pin_exec = aumid
                            .as_deref()
                            .map(|id| format!("shell:AppsFolder\\{id}"))
                            .unwrap_or_else(|| exe_path.clone());
                        let win_meta = self.running_windows.iter().find(|w| w.hwnd_raw == rh);
                        let target = AppMenuTarget {
                            is_pinned: false,
                            pinned_index: None,
                            pinned_count,
                            id: String::new(),
                            name: app_name.clone(),
                            exec_path: pin_exec.clone(),
                            args: String::new(),
                            icon_path: String::new(),
                            running_hwnd: Some(rh),
                            is_foreground: win_meta.is_some_and(|w| w.is_foreground),
                            is_minimized: win_meta.is_some_and(|w| w.is_minimized),
                        };
                        if let Some(choice) =
                            show_dock_app_menu(&self.device, &self.last_menu_theme, &target)
                        {
                            match choice {
                                DockContextChoice::LaunchOrFocusApp => {
                                    activate_or_toggle_window(rh);
                                }
                                DockContextChoice::PinApp => {
                                    out.push(DockEvent::PinRunningApp {
                                        name: app_name,
                                        exec_path: pin_exec,
                                        args: String::new(),
                                        icon_path: String::new(),
                                    });
                                }
                                DockContextChoice::CloseAppWindow => {
                                    close_window(rh);
                                    out.push(DockEvent::CloseAppWindow { hwnd: rh });
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(
                        ref act @ (HitAction::MediaPrev
                        | HitAction::MediaPlayPause
                        | HitAction::MediaNext
                        | HitAction::MediaWidgetZone { .. }
                        | HitAction::Weather { .. }
                        | HitAction::AlarmsTimers { .. }
                        | HitAction::HardwareStats { .. }
                        | HitAction::Battery { .. }
                        | HitAction::SystemBattery { .. }
                        | HitAction::Connectivity { .. }
                        | HitAction::VolumeMute { .. }
                        | HitAction::Clock { .. }
                        | HitAction::TrayOverflow { .. }
                        | HitAction::Settings { .. }
                        | HitAction::Power { .. }
                        | HitAction::CustomButton { .. }),
                    ) => {
                        let (wid, wkind) = match act {
                            HitAction::MediaPrev
                            | HitAction::MediaPlayPause
                            | HitAction::MediaNext => (
                                DockWidgetKind::MediaLyrics.default_id().to_string(),
                                DockWidgetKind::MediaLyrics,
                            ),
                            HitAction::MediaWidgetZone { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::MediaLyrics)
                            }
                            HitAction::Weather { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::Weather)
                            }
                            HitAction::AlarmsTimers { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::AlarmsTimers)
                            }
                            HitAction::HardwareStats { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::HardwareStats)
                            }
                            HitAction::Battery { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::Battery)
                            }
                            HitAction::SystemBattery { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::SystemBattery)
                            }
                            HitAction::Connectivity { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::Connectivity)
                            }
                            HitAction::VolumeMute { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::QuickControls)
                            }
                            HitAction::Clock { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::Clock)
                            }
                            HitAction::TrayOverflow { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::TrayOverflow)
                            }
                            HitAction::Settings { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::TraySettings)
                            }
                            HitAction::Power { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::Power)
                            }
                            HitAction::CustomButton { widget_id, .. } => {
                                (widget_id.clone(), DockWidgetKind::CustomButton)
                            }
                            _ => unreachable!(),
                        };
                        let effective = mcfg.effective_widgets(&self.cached_dock_cfg.custom_buttons);
                        let wcfg = effective
                            .into_iter()
                            .find(|w| w.id == wid)
                            .unwrap_or(DockWidgetConfig {
                                id: wid.clone(),
                                kind: wkind,
                                zone: wkind.default_zone(),
                                visible: true,
                                label: String::new(),
                                command: String::new(),
                                args: String::new(),
                                icon_path: String::new(),
                            });
                        if let Some(choice) =
                            show_dock_widget_menu(&self.device, &self.last_menu_theme, &wcfg, mcfg)
                        {
                            push_context_choice_event(choice, &mon_id, Some((wid, wkind)), &mut out);
                        }
                    }
                    Some(HitAction::Launcher) | None => {
                        if let Some(choice) = show_general_dock_menu(
                            &self.device,
                            &self.last_menu_theme,
                            mcfg,
                            self.widgets_edit_mode,
                        ) {
                            push_context_choice_event(choice, &mon_id, None, &mut out);
                        }
                    }
                }
            }
        }

        if dismiss_active_popup {
            self.close_all_popups();
        }
        if let Some((mon, pos, dock_rect, cx, cy)) = toggle_flyout_req {
            self.tray_flyout.close_immediately();
            self.widget_popup.close_immediately();
            let bd = self
                .backdrop_for_monitor(&mon.id)
                .or_else(|| self.backdrop_for_rect(mon.x, mon.y, mon.width, mon.height))
                .cloned();
            let _ = self.timers.toggle_flyout(
                &self.device,
                &mon,
                pos,
                dock_rect,
                cx,
                cy,
                bd.as_ref(),
            );
        }
        if let Some((mon, pos, dock_rect, cx, cy)) = toggle_tray_flyout_req {
            self.timers.close_immediately();
            self.widget_popup.close_immediately();
            let bd = self
                .backdrop_for_monitor(&mon.id)
                .or_else(|| self.backdrop_for_rect(mon.x, mon.y, mon.width, mon.height))
                .cloned();
            let _ = self.tray_flyout.toggle_flyout(
                &self.device,
                &mon,
                pos,
                dock_rect,
                cx,
                cy,
                bd.as_ref(),
            );
        }
        if let Some((kind, mon, pos, dock_rect, cx, cy)) = toggle_widget_popup_req {
            if kind == WidgetPopupKind::SystemBattery {
                self.last_system_battery = query_system_battery_status();
                self.last_system_battery_poll = Instant::now();
            }
            self.timers.close_immediately();
            self.tray_flyout.close_immediately();
            let bd = self
                .backdrop_for_monitor(&mon.id)
                .or_else(|| self.backdrop_for_rect(mon.x, mon.y, mon.width, mon.height))
                .cloned();
            let _ = self.widget_popup.toggle_popup(
                &self.device,
                kind,
                &mon,
                pos,
                dock_rect,
                cx,
                cy,
                bd.as_ref(),
            );
        }

        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        hw: &HardwareSnapshot,
        media: &MediaSnapshot,
        battery: &BatterySnapshot,
        connectivity: &ConnectivitySnapshot,
        dt: f32,
        time_sec: f32,
        cursor_screen: Option<[i32; 2]>,
        fullscreen: &FullscreenReport,
    ) -> Result<bool> {
        if !cfg.dock.enabled {
            return Ok(false);
        }

        self.cached_dock_cfg = cfg.dock.clone();
        self.last_menu_theme = GlassMenuTheme {
            tokens: tokens.clone(),
            accent,
            opacity: cfg.glass.effective_popups(),
        };
        self.widgets_edit_mode = cfg.widgets.edit_mode;
        self.timers.sync_alarms_from_config(&cfg.dock.alarms);

        let mut any_animating = self.timers.tick(dt);
        if self.last_system_battery_poll.elapsed() >= Duration::from_secs(5) {
            self.last_system_battery = query_system_battery_status();
            self.last_system_battery_poll = Instant::now();
        }
        self.last_weather = self
            .weather
            .poll(&cfg.dock.weather_city, cfg.dock.weather_fahrenheit);
        self.last_lyrics = if (cfg.dock.show_lyrics_in_dock || self.widget_popup.is_visible())
            && media.active
            && !media.title.is_empty()
        {
            self.lyrics.request_or_get(
                &media.title,
                &media.artist,
                &media.album,
                media.duration_sec,
                media.live_position_sec(),
            )
        } else {
            LyricsState::default()
        };

        let audio = self.audio;
        let now_str = current_clock_strings(cfg.dock.clock_24h, cfg.dock.clock_show_seconds);
        let (timer_badge, timer_active) =
            self.timers.pill_badge(self.active_alarm_label.as_deref());

        let popup_opacity = cfg.glass.effective_popups();
        if self.timers.is_visible() {
            any_animating |=
                self.timers
                    .render_flyout(tokens, accent, popup_opacity, time_sec, dt)?;
        }
        if self.tray_flyout.is_visible() {
            any_animating |=
                self.tray_flyout
                    .render_flyout(tokens, accent, popup_opacity, time_sec, dt)?;
        }
        if self.widget_popup.is_visible() {
            any_animating |= self.widget_popup.render_popup(&PopupRenderContext {
                cfg,
                tokens,
                accent,
                hw,
                media,
                lyrics: &self.last_lyrics,
                weather: &self.last_weather,
                battery,
                system_battery: &self.last_system_battery,
                connectivity,
                audio,
                time_sec,
                dt,
            })?;
        }

        let popup_mon = self.active_popup_monitor_id().map(str::to_string);
        let conn_popup_open = self.is_connectivity_popup_open();
        let sys_batt_popup_open = self.is_system_battery_popup_open();
        let power_popup_open = self.is_power_popup_open();
        let thumb_len = media.thumbnail_bytes.as_ref().map(|b| b.len()).unwrap_or(0);
        let album_sig = format!("{}:{}:{}", media.title, media.artist, thumb_len);

        for inst in &mut self.instances {
            if inst.last_album_sig != album_sig {
                inst.last_album_sig = album_sig.clone();
                inst.album_art_bmp = media.thumbnail_bytes.as_ref().and_then(|bytes| {
                    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
                    let (aw, ah) = img.dimensions();
                    create_bitmap_from_rgba(&inst.surface.d2d_ctx, aw, ah, img.as_raw())
                });
            }
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            if inst.cached_mcfg != mcfg {
                inst.force_redraw = true;
            }
            inst.cached_mcfg = mcfg.clone();
            let scfg = surface_cfg(&mcfg);
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);

            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surf_thick,
                0.0,
            );
            let mon_fullscreen = fullscreen.is_fullscreen_on_monitor(inst.monitor.hmonitor_raw);
            let popup_pinned = !mon_fullscreen && popup_mon.as_deref() == Some(inst.monitor.id.as_str());
            let desktop_pinned = is_desktop_auto_hide_pinned(
                &mcfg,
                mon_fullscreen,
                self.monitors_with_dock_overlap
                    .contains(&inst.monitor.hmonitor_raw),
            );
            if matches!(mcfg.visibility, DockVisibilityMode::AutoHide) || mon_fullscreen {
                let was_hidden = inst.hide_spring.target > 0.5;
                let should_hide = if popup_pinned || desktop_pinned {
                    false
                } else {
                    compute_should_hide(
                        &inst.monitor,
                        &mcfg,
                        base_rect,
                        cursor_screen,
                        mon_fullscreen,
                        was_hidden,
                    )
                };
                if mon_fullscreen {
                    inst.leave_started_at = None;
                    inst.revealed_by_cursor = false;
                    if should_hide {
                        inst.hide_spring.set_target(1.0);
                        inst.cursor_local = None;
                        inst.hover_spring.set_target(0.0);
                    } else {
                        inst.hide_spring.set_target(0.0);
                        update_cursor_hover(inst, base_rect, cursor_screen);
                    }
                } else if should_hide {
                    if was_hidden || !inst.revealed_by_cursor {
                        inst.leave_started_at = None;
                        inst.revealed_by_cursor = false;
                        inst.hide_spring.set_target(1.0);
                        inst.cursor_local = None;
                        inst.hover_spring.set_target(0.0);
                    } else {
                        let started = inst.leave_started_at.get_or_insert_with(Instant::now);
                        if started.elapsed() >= Duration::from_millis(AUTO_HIDE_LEAVE_DELAY_MS) {
                            inst.leave_started_at = None;
                            inst.revealed_by_cursor = false;
                            inst.hide_spring.set_target(1.0);
                            inst.cursor_local = None;
                            inst.hover_spring.set_target(0.0);
                        } else {
                            inst.hide_spring.set_target(0.0);
                            update_cursor_hover(inst, base_rect, cursor_screen);
                        }
                    }
                } else {
                    if was_hidden {
                        inst.surface.set_topmost(true);
                        inst.is_topmost = true;
                        inst.backdrop_dirty = true;
                    }
                    inst.leave_started_at = None;
                    inst.revealed_by_cursor = !desktop_pinned && !popup_pinned;
                    inst.hide_spring.set_target(0.0);
                    update_cursor_hover(inst, base_rect, cursor_screen);
                }
            } else {
                inst.leave_started_at = None;
                inst.revealed_by_cursor = false;
                inst.hide_spring.set_target(0.0);
                update_cursor_hover(inst, base_rect, cursor_screen);
            }

            if mon_fullscreen != inst.was_fullscreen_topmost {
                inst.was_fullscreen_topmost = mon_fullscreen;
                let desired_top = !mon_fullscreen;
                if inst.is_topmost != desired_top {
                    inst.surface.set_topmost(desired_top);
                    inst.is_topmost = desired_top;
                }
            } else if !mon_fullscreen && !inst.is_topmost {
                inst.surface.set_topmost(true);
                inst.is_topmost = true;
            }

            if inst.hide_spring.step(dt) {
                any_animating = true;
            }
            if inst.hover_spring.step(dt) {
                any_animating = true;
            }

            let unpinned_running: Vec<&RunningWindow> = if mcfg.show_running_apps {
                self.running_windows
                    .iter()
                    .filter(|w| {
                        !cfg.dock
                            .pinned_apps
                            .iter()
                            .any(|p| app_matches_window(p, &w.exe_path, w.aumid.as_deref()))
                    })
                    .take(8)
                    .collect()
            } else {
                Vec::new()
            };

            let effective_widgets = mcfg.effective_widgets(&cfg.dock.custom_buttons);
            let active_lyric = if cfg.dock.show_lyrics_in_dock && mcfg.show_lyrics {
                self.last_lyrics.active_line.as_deref()
            } else {
                None
            };
            let len_dip = compute_dock_length_dip(
                cfg,
                &mcfg,
                &effective_widgets,
                unpinned_running.len(),
                media,
                active_lyric,
                &self.last_weather,
                battery,
                &self.last_system_battery,
                timer_badge.as_deref(),
            );
            inst.last_length_dip = len_dip;

            let target_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                len_dip,
                surf_thick,
                inst.hide_spring.value,
            );
            inst.pos_x_spring.set_target(target_rect.x as f32);
            inst.pos_y_spring.set_target(target_rect.y as f32);
            inst.width_spring.set_target(target_rect.width as f32);
            inst.height_spring.set_target(target_rect.height as f32);

            let mut bounds_animating = false;
            bounds_animating |= inst.pos_x_spring.step_with_epsilon(dt, 0.35, 1.5);
            bounds_animating |= inst.pos_y_spring.step_with_epsilon(dt, 0.35, 1.5);
            bounds_animating |= inst.width_spring.step_with_epsilon(dt, 0.35, 1.5);
            bounds_animating |= inst.height_spring.step_with_epsilon(dt, 0.35, 1.5);
            if bounds_animating {
                any_animating = true;
            }

            let rect = DockRect {
                x: inst.pos_x_spring.value.round() as i32,
                y: inst.pos_y_spring.value.round() as i32,
                width: (inst.width_spring.value.round() as i32).max(32),
                height: (inst.height_spring.value.round() as i32).max(32),
            };
            if inst.last_rect != Some(rect) {
                inst.surface.set_bounds(
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    inst.monitor.scale_factor,
                )?;
                inst.last_rect = Some(rect);
                inst.force_redraw = true;
            }

            // Skip GPU rendering when auto-hide has completely slid offscreen to avoid idle work.
            if inst.hide_spring.value >= 0.999 && inst.hide_spring.target > 0.5 && !bounds_animating {
                continue;
            }

            let cached_bd = self
                .cached_backdrops
                .iter()
                .find(|(m, _)| m.id == inst.monitor.id)
                .or_else(|| {
                    let cx = base_rect.x + base_rect.width / 2;
                    let cy = base_rect.y + base_rect.height / 2;
                    self.cached_backdrops
                        .iter()
                        .find(|(m, _)| m.contains_point(cx, cy))
                })
                .map(|(_, bd)| bd);
            if let Some(bd) = cached_bd {
                let target_arr = [rect.x, rect.y, rect.width, rect.height];
                if inst.backdrop_dirty || inst.last_backdrop_rect != target_arr {
                    // Keep UV refraction synced with clean wallpaper on resize/slide frames at zero cost.
                    inst.surface.set_shared_backdrop(
                        bd,
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                    );
                    inst.last_backdrop_rect = target_arr;
                    inst.backdrop_version = inst.backdrop_version.wrapping_add(1);
                    inst.force_redraw = true;
                    inst.backdrop_dirty = false;
                }
            } else {
                let settled_visible = inst.hide_spring.value < 0.02
                    && !mon_fullscreen
                    && (inst.width_spring.value - target_rect.width as f32).abs() < 2.0;
                if settled_visible {
                    let resting_arr = [
                        base_rect.x,
                        base_rect.y,
                        base_rect.width,
                        base_rect.height,
                    ];
                    let shifted = rect_shifted_significantly(resting_arr, inst.last_backdrop_rect);
                    if inst.backdrop_dirty
                        || (shifted
                            && inst.last_backdrop_refresh.elapsed() >= Duration::from_millis(350))
                    {
                        inst.surface.refresh_backdrop_blur_rect(
                            base_rect.x,
                            base_rect.y,
                            base_rect.width,
                            base_rect.height,
                            2,
                        );
                        inst.last_backdrop_rect = resting_arr;
                        inst.last_backdrop_refresh = Instant::now();
                        inst.backdrop_dirty = false;
                        inst.backdrop_version = inst.backdrop_version.wrapping_add(1);
                        inst.force_redraw = true;
                    }
                }
            }

            let overlapped_by_app = self
                .running_windows
                .iter()
                .any(|w| !w.is_minimized && rect_intersects_dock(w.rect, base_rect));
            let overlap_target = if overlapped_by_app { 1.0 } else { 0.0 };
            if (inst.app_overlap_blend - overlap_target).abs() > 0.005 {
                let rate = 1.0 - (-16.0 * dt).exp();
                inst.app_overlap_blend += (overlap_target - inst.app_overlap_blend) * rate;
                if (inst.app_overlap_blend - overlap_target).abs() <= 0.005 {
                    inst.app_overlap_blend = overlap_target;
                } else {
                    any_animating = true;
                }
            } else {
                inst.app_overlap_blend = overlap_target;
            }

            let sw = inst.surface.width as f32;
            let sh = inst.surface.height as f32;
            let mut glass = make_dock_glass_uniform(
                tokens,
                accent,
                cfg.glass.effective_dock(),
                sw,
                sh,
                inst.monitor.scale_factor,
                time_sec,
                inst.hover_spring.value,
                inst.cursor_local,
            );
            let backdrop_vis = (1.0 - inst.app_overlap_blend).clamp(0.0, 1.0);
            glass.blur_mix *= backdrop_vis;
            glass.refraction_strength *= backdrop_vis;
            glass.chromatic_strength *= backdrop_vis;

            let pinned = &cfg.dock.pinned_apps;
            let all_running = &self.running_windows;
            let max_mag = cfg.dock.hover_magnification.clamp(1.0, 1.22);
            let drag_ref = inst.drag_state.as_ref();
            let weather_snap = &self.last_weather;
            let tray_open = self.tray_flyout.is_open_active();
            let popup_active_here = popup_mon.as_deref() == Some(inst.monitor.id.as_str());

            let render_hash = {
                let mut h = DefaultHasher::new();
                for c in glass.tint_color {
                    c.to_bits().hash(&mut h);
                }
                for c in glass.accent_color {
                    c.to_bits().hash(&mut h);
                }
                for c in glass.specular_color {
                    c.to_bits().hash(&mut h);
                }
                glass.blur_mix.to_bits().hash(&mut h);
                glass.refraction_strength.to_bits().hash(&mut h);
                glass.chromatic_strength.to_bits().hash(&mut h);
                glass.corner_radius.to_bits().hash(&mut h);
                glass.is_oled_pure.to_bits().hash(&mut h);
                glass.resolution[0].to_bits().hash(&mut h);
                glass.resolution[1].to_bits().hash(&mut h);
                glass.panel_size[0].to_bits().hash(&mut h);
                glass.panel_size[1].to_bits().hash(&mut h);
                inst.monitor.scale_factor.to_bits().hash(&mut h);
                inst.hide_spring.value.to_bits().hash(&mut h);
                inst.hover_spring.value.to_bits().hash(&mut h);
                inst.pos_x_spring.value.to_bits().hash(&mut h);
                inst.pos_y_spring.value.to_bits().hash(&mut h);
                inst.width_spring.value.to_bits().hash(&mut h);
                inst.height_spring.value.to_bits().hash(&mut h);
                inst.app_overlap_blend.to_bits().hash(&mut h);
                inst.backdrop_version.hash(&mut h);
                cfg.dock.icon_size.to_bits().hash(&mut h);
                cfg.dock.clock_24h.hash(&mut h);
                cfg.dock.clock_show_seconds.hash(&mut h);
                cfg.dock.show_lyrics_in_dock.hash(&mut h);
                cfg.dock.weather_fahrenheit.hash(&mut h);
                max_mag.to_bits().hash(&mut h);
                now_str.0.hash(&mut h);
                now_str.1.hash(&mut h);
                (hw.cpu_percent.round() as i32).hash(&mut h);
                (hw.ram_percent.round() as i32).hash(&mut h);
                (hw.disk_percent.round() as i32).hash(&mut h);
                ((hw.net_kb_per_sec / 10.0).round() as i64).hash(&mut h);
                hw.gpu_percent.map(|g| g.round() as i32).hash(&mut h);
                hw.gpu_temp_c.hash(&mut h);
                media.active.hash(&mut h);
                media.is_playing.hash(&mut h);
                inst.last_album_sig.hash(&mut h);
                if media.active {
                    let pos_q = if media.is_playing {
                        media.live_position_sec().floor() as i64
                    } else {
                        media.position_sec.floor() as i64
                    };
                    pos_q.hash(&mut h);
                    (media.duration_sec.round() as i64).hash(&mut h);
                }
                active_lyric.hash(&mut h);
                weather_snap.available.hash(&mut h);
                (weather_snap.temperature.round() as i32).hash(&mut h);
                weather_snap.fetched_epoch_secs.hash(&mut h);
                (audio.volume_percent.round() as i32).hash(&mut h);
                audio.muted.hash(&mut h);
                timer_badge.hash(&mut h);
                timer_active.hash(&mut h);
                battery.revision.hash(&mut h);
                self.last_system_battery.has_battery.hash(&mut h);
                self.last_system_battery.percent.hash(&mut h);
                self.last_system_battery.ac_online.hash(&mut h);
                self.last_system_battery.is_charging.hash(&mut h);
                self.last_system_battery.battery_saver.hash(&mut h);
                self.last_system_battery.power_mode.hash(&mut h);
                connectivity.revision.hash(&mut h);
                conn_popup_open.hash(&mut h);
                sys_batt_popup_open.hash(&mut h);
                power_popup_open.hash(&mut h);
                cfg.battery.enabled.hash(&mut h);
                cfg.battery.hide_when_empty.hash(&mut h);
                cfg.battery.show_percentage_text.hash(&mut h);
                cfg.battery.auto_compact_when_crowded.hash(&mut h);
                let visible_batt = cfg.battery.visible_sorted_devices(&battery.devices);
                visible_batt.len().hash(&mut h);
                let mut any_batt_critical = false;
                for dev in &visible_batt {
                    dev.id.hash(&mut h);
                    dev.percentage.hash(&mut h);
                    dev.is_charging.hash(&mut h);
                    dev.is_asleep.hash(&mut h);
                    let (_, crit_th) = cfg.battery.get_device_thresholds(&dev.id);
                    if !dev.is_charging && dev.percentage <= crit_th {
                        any_batt_critical = true;
                    }
                }
                if any_batt_critical {
                    ((time_sec * 12.0).round() as i32).hash(&mut h);
                }
                pinned.len().hash(&mut h);
                for p in pinned {
                    p.id.hash(&mut h);
                    p.name.hash(&mut h);
                    p.exec_path.hash(&mut h);
                    p.icon_path.hash(&mut h);
                }
                all_running.len().hash(&mut h);
                for w in all_running {
                    w.hwnd_raw.hash(&mut h);
                    w.is_foreground.hash(&mut h);
                    w.is_minimized.hash(&mut h);
                    w.title.hash(&mut h);
                }
                effective_widgets.len().hash(&mut h);
                for ew in &effective_widgets {
                    std::mem::discriminant(&ew.kind).hash(&mut h);
                    std::mem::discriminant(&ew.zone).hash(&mut h);
                    ew.visible.hash(&mut h);
                    ew.label.hash(&mut h);
                    ew.icon_path.hash(&mut h);
                }
                inst.cursor_local
                    .map(|[x, y]| [(x * 2.0).round() as i32, (y * 2.0).round() as i32])
                    .hash(&mut h);
                if let Some(d) = drag_ref {
                    true.hash(&mut h);
                    d.from_index.hash(&mut h);
                    d.current_index.hash(&mut h);
                    d.active.hash(&mut h);
                    (d.current_dip[0].round() as i32).hash(&mut h);
                    (d.current_dip[1].round() as i32).hash(&mut h);
                } else {
                    false.hash(&mut h);
                }
                tray_open.hash(&mut h);
                popup_active_here.hash(&mut h);
                h.finish()
            };

            if !inst.force_redraw
                && !inst.was_internal_animating
                && !bounds_animating
                && drag_ref.is_none()
                && render_hash == inst.last_render_hash
            {
                continue;
            }

            let dwrite = inst.surface.device.dwrite_factory.clone();
            let d2d_factory = inst.surface.device.d2d_factory.clone();
            let cursor_dip = inst.cursor_local;
            let hits = &mut inst.hits;
            hits.clear();
            let icon_cache = &mut inst.icon_cache;
            let hover_weights = &mut inst.hover_weights;
            hover_weights.insert(
                "_tray_flyout_open".into(),
                if tray_open { 1.0 } else { 0.0 },
            );
            let conn_open = self.widget_popup.open_kind() == Some(WidgetPopupKind::Connectivity)
                && self.widget_popup.active_monitor_id() == Some(inst.monitor.id.as_str());
            hover_weights.insert(
                "_conn_popup_open".into(),
                if conn_open { 1.0 } else { 0.0 },
            );
            let sys_batt_open =
                self.widget_popup.open_kind() == Some(WidgetPopupKind::SystemBattery)
                    && self.widget_popup.active_monitor_id() == Some(inst.monitor.id.as_str());
            hover_weights.insert(
                "_sys_batt_popup_open".into(),
                if sys_batt_open { 1.0 } else { 0.0 },
            );
            let power_open = self.widget_popup.open_kind() == Some(WidgetPopupKind::Power)
                && self.widget_popup.active_monitor_id() == Some(inst.monitor.id.as_str());
            hover_weights.insert(
                "_power_popup_open".into(),
                if power_open { 1.0 } else { 0.0 },
            );
            let last_pinned_slots = &mut inst.last_pinned_slots;
            last_pinned_slots.clear();
            let album_bmp = inst.album_art_bmp.as_ref();
            let mut frame_animating = false;

            let battery_pulse = if cfg.battery.enabled
                && cfg
                    .battery
                    .visible_sorted_devices(&battery.devices)
                    .iter()
                    .any(|d| !d.is_charging && d.percentage <= cfg.battery.get_device_thresholds(&d.id).1)
            {
                frame_animating = true;
                (time_sec * 4.2).sin() * 0.5 + 0.5
            } else {
                0.0
            };

            inst.surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
                draw_dock_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    mcfg.position,
                    &mcfg,
                    &effective_widgets,
                    cfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    album_bmp,
                    active_lyric,
                    weather_snap,
                    battery,
                    &self.last_system_battery,
                    connectivity,
                    battery_pulse,
                    &audio,
                    &now_str,
                    pinned,
                    all_running,
                    &unpinned_running,
                    timer_badge.as_deref(),
                    timer_active,
                    cursor_dip,
                    max_mag,
                    dt,
                    drag_ref,
                    last_pinned_slots,
                    hits,
                    icon_cache,
                    hover_weights,
                    &mut frame_animating,
                );
            })?;
            inst.was_internal_animating = frame_animating;
            any_animating |= frame_animating;
            inst.last_render_hash = render_hash;
            inst.force_redraw = false;
        }

        Ok(any_animating)
    }
}

fn push_context_choice_event(
    choice: DockContextChoice,
    mon_id: &str,
    widget: Option<(String, DockWidgetKind)>,
    out: &mut Vec<DockEvent>,
) {
    match choice {
        DockContextChoice::OpenLauncher => out.push(DockEvent::OpenLauncher(mon_id.to_string())),
        DockContextChoice::OpenSettings => out.push(DockEvent::OpenSettings),
        DockContextChoice::ToggleDesktopWidgetsEdit => {
            out.push(DockEvent::ToggleDesktopWidgetsEdit)
        }
        DockContextChoice::OpenTrayMenu => out.push(DockEvent::OpenContextMenu),
        DockContextChoice::ConfigureWidget => {
            if let Some((wid, kind)) = widget {
                out.push(DockEvent::ConfigureDockWidget {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                    kind,
                });
            }
        }
        DockContextChoice::MoveWidgetLeft => {
            if let Some((wid, _)) = widget {
                out.push(DockEvent::MoveDockWidgetLeft {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                });
            }
        }
        DockContextChoice::MoveWidgetRight => {
            if let Some((wid, _)) = widget {
                out.push(DockEvent::MoveDockWidgetRight {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                });
            }
        }
        DockContextChoice::SetWidgetZone(zone) => {
            if let Some((wid, _)) = widget {
                out.push(DockEvent::SetDockWidgetZone {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                    zone,
                });
            }
        }
        DockContextChoice::HideWidget => {
            if let Some((wid, kind)) = widget {
                out.push(DockEvent::HideDockWidget {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                    kind,
                });
            }
        }
        DockContextChoice::AddWidget(kind) => {
            out.push(DockEvent::AddDockWidget {
                monitor_id: mon_id.to_string(),
                kind,
            });
        }
        DockContextChoice::AddCustomButton => {
            out.push(DockEvent::AddCustomDockButton {
                monitor_id: mon_id.to_string(),
            });
        }
        _ => {}
    }
}

fn horizontal_media_width_dip(media: &MediaSnapshot, lyric: Option<&str>) -> f32 {
    if media.active && !media.title.is_empty() {
        if lyric.is_some() {
            254.0
        } else {
            222.0
        }
    } else {
        76.0
    }
}

#[allow(clippy::too_many_arguments)]
fn horizontal_widget_width_dip(
    w: &DockWidgetConfig,
    cfg: &MiniGlassConfig,
    clock_is_wide: bool,
    media: &MediaSnapshot,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    alarm_lbl: Option<&str>,
    battery_max_w: f32,
) -> f32 {
    match w.kind {
        DockWidgetKind::Launcher => 34.0,
        DockWidgetKind::AppsStrip => 0.0,
        DockWidgetKind::MediaLyrics => horizontal_media_width_dip(media, lyric),
        DockWidgetKind::Weather => {
            if weather.available {
                56.0
            } else {
                48.0
            }
        }
        DockWidgetKind::AlarmsTimers => {
            if alarm_lbl.is_some() {
                68.0
            } else {
                30.0
            }
        }
        DockWidgetKind::HardwareStats => 138.0,
        DockWidgetKind::Battery => resolve_battery_dock_layout(cfg, battery, battery_max_w).0,
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery {
                58.0
            } else {
                0.0
            }
        }
        DockWidgetKind::Connectivity => 54.0,
        DockWidgetKind::QuickControls => 60.0,
        DockWidgetKind::Clock => {
            if clock_is_wide {
                70.0
            } else {
                58.0
            }
        }
        DockWidgetKind::TrayOverflow => 28.0,
        DockWidgetKind::TraySettings => 32.0,
        DockWidgetKind::Power => 32.0,
        DockWidgetKind::CustomButton => {
            if w.label.trim().is_empty() {
                32.0
            } else {
                78.0
            }
        }
    }
}

fn vertical_widget_height_dip(
    w: &DockWidgetConfig,
    cfg: &MiniGlassConfig,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    alarm_lbl: Option<&str>,
) -> f32 {
    match w.kind {
        DockWidgetKind::Launcher => 34.0,
        DockWidgetKind::AppsStrip => 0.0,
        DockWidgetKind::MediaLyrics => 44.0,
        DockWidgetKind::Weather => 30.0,
        DockWidgetKind::AlarmsTimers => {
            if alarm_lbl.is_some() {
                22.0
            } else {
                24.0
            }
        }
        DockWidgetKind::HardwareStats => 32.0,
        DockWidgetKind::Battery => {
            if battery_widget_has_content(cfg, battery) {
                34.0
            } else {
                0.0
            }
        }
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery {
                34.0
            } else {
                0.0
            }
        }
        DockWidgetKind::Connectivity => 32.0,
        DockWidgetKind::QuickControls => 34.0,
        DockWidgetKind::Clock => 31.0,
        DockWidgetKind::TrayOverflow => 28.0,
        DockWidgetKind::TraySettings => 32.0,
        DockWidgetKind::Power => 32.0,
        DockWidgetKind::CustomButton => 32.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_dock_length_dip(
    cfg: &MiniGlassConfig,
    mcfg: &DockMonitorConfig,
    widgets: &[DockWidgetConfig],
    unpinned_count: usize,
    media: &MediaSnapshot,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    alarm_lbl: Option<&str>,
) -> f32 {
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    let app_count = cfg.dock.pinned_apps.len() + unpinned_count;
    let slot_step = 42.0f32;
    let apps_len = app_count as f32 * slot_step;

    let clock_is_wide = cfg.dock.clock_show_seconds || !cfg.dock.clock_24h;
    let zone_len = |zone: DockZone| -> f32 {
        let items: Vec<&DockWidgetConfig> = widgets
            .iter()
            .filter(|w| {
                w.visible
                    && w.zone == zone
                    && w.kind != DockWidgetKind::AppsStrip
                    && (w.kind != DockWidgetKind::Battery || battery_widget_has_content(cfg, battery))
                    && (w.kind != DockWidgetKind::SystemBattery || system_battery.has_battery)
            })
            .collect();
        if items.is_empty() {
            return 0.0;
        }
        let mut total = 0.0f32;
        for (idx, w) in items.iter().enumerate() {
            if idx > 0 {
                total += if is_vertical { 10.0 } else { 14.0 };
            }
            total += if is_vertical {
                vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl)
            } else {
                horizontal_widget_width_dip(
                    w,
                    cfg,
                    clock_is_wide,
                    media,
                    lyric,
                    weather,
                    battery,
                    system_battery,
                    alarm_lbl,
                    260.0,
                )
            };
        }
        total
    };

    let left_z = zone_len(DockZone::Left);
    let center_z = zone_len(DockZone::Center);
    let right_z = zone_len(DockZone::Right);

    let mut capsule_len = if is_vertical { 20.0 } else { 24.0 };
    if left_z > 0.0 {
        capsule_len += left_z + if is_vertical { 16.0 } else { 17.0 };
    }
    capsule_len += apps_len + center_z;
    if right_z > 0.0 {
        capsule_len += right_z + if is_vertical { 14.0 } else { 17.0 };
    }
    let min_len = if is_vertical { 220.0 } else { 250.0 };
    capsule_len.max(min_len) + SHADOW_PAD_DIP * 2.0
}

#[allow(clippy::too_many_arguments)]
fn make_dock_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    dock_opacity: f32,
    sw: f32,
    sh: f32,
    scale_factor: f32,
    time_sec: f32,
    hover: f32,
    cursor_local: Option<[f32; 2]>,
) -> GlassUniforms {
    let pad_px = SHADOW_PAD_DIP * scale_factor;
    let cap_w_px = (sw - pad_px * 2.0).max(20.0);
    let cap_h_px = (sh - pad_px * 2.0).max(20.0);
    let cap_radius_px = (cap_w_px.min(cap_h_px) * 0.5).min(tokens.corner_radius * scale_factor);
    let cursor_px = cursor_local
        .map(|[x, y]| [x * scale_factor, y * scale_factor])
        .unwrap_or([sw * 0.5, sh * 0.5]);

    let mut uni = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad_px, pad_px, cap_w_px, cap_h_px],
        cap_radius_px,
        time_sec,
        hover,
        cursor_px,
    );
    apply_surface_opacity(&mut uni, tokens, dock_opacity);
    uni
}

fn measure_text_width(dwrite: &IDWriteFactory, text: &str, size: f32, weight: u16) -> f32 {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return text.len() as f32 * size * 0.58;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, 400.0, 40.0) else {
            return text.len() as f32 * size * 0.58;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.widthIncludingTrailingWhitespace
        } else {
            text.len() as f32 * size * 0.58
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_vcenter(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
    align_right: bool,
) {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return;
    };
    unsafe {
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if align_right {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let drect = D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            };
            let rt: &ID2D1RenderTarget = ctx;
            rt.DrawText(
                &wide,
                &fmt,
                &drect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn step_scale(
    weights: &mut HashMap<String, f32>,
    key: &str,
    target_scale: f32,
    dt: f32,
    any_animating: &mut bool,
) -> f32 {
    let cur = weights.entry(key.to_string()).or_insert(1.0);
    if (*cur - target_scale).abs() > 0.002 {
        let rate = 1.0 - (-20.0 * dt).exp();
        *cur += (target_scale - *cur) * rate;
        if (*cur - target_scale).abs() <= 0.002 {
            *cur = target_scale;
        } else {
            *any_animating = true;
        }
    } else {
        *cur = target_scale;
    }
    *cur
}

fn draw_miniglass_lens_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], accent: [f32; 4]) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let outer_r = sz * 0.47;
    draw_glass_pill(
        ctx,
        [cx - outer_r, cy - outer_r, outer_r * 2.0, outer_r * 2.0],
        outer_r,
        [0.06, 0.09, 0.15, 0.94],
        [accent[0], accent[1], accent[2], 0.48],
        0.9,
    );
    let core_r = sz * 0.32;
    draw_glass_pill(
        ctx,
        [cx - core_r, cy - core_r, core_r * 2.0, core_r * 2.0],
        core_r,
        [
            (accent[0] * 0.58 + 0.12).min(1.0),
            (accent[1] * 0.82 + 0.12).min(1.0),
            1.0,
            0.96,
        ],
        [1.0, 1.0, 1.0, 0.28],
        0.65,
    );
    draw_glass_pill(
        ctx,
        [
            cx - core_r * 0.54,
            cy - core_r * 0.64,
            core_r * 0.88,
            core_r * 0.44,
        ],
        core_r * 0.22,
        [1.0, 1.0, 1.0, 0.42],
        [0.0; 4],
        0.0,
    );
}

fn draw_dock_terminal_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    accent: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let r = sz * 0.25;
    draw_glass_pill(
        ctx,
        rect,
        r,
        [0.08, 0.10, 0.15, 0.94],
        [1.0, 1.0, 1.0, 0.08],
        0.75,
    );
    let x = rect[0] + rect[2] * 0.26;
    let y = rect[1] + rect[3] * 0.34;
    let w = rect[2] * 0.48;
    let h = rect[3] * 0.34;
    unsafe {
        let stroke = d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok();
        let brush = ctx
            .CreateSolidColorBrush(
                &d2d_color([accent[0].max(0.45), accent[1].max(0.84), 1.0, 0.98]),
                None,
            )
            .ok();
        if let (Some(brush), Some(stroke)) = (brush, stroke) {
            let sw = (sz * 0.078).max(1.5);
            ctx.DrawLine(
                D2D_POINT_2F { x, y },
                D2D_POINT_2F {
                    x: x + w * 0.34,
                    y: y + h * 0.44,
                },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F {
                    x: x + w * 0.34,
                    y: y + h * 0.44,
                },
                D2D_POINT_2F { x, y: y + h * 0.88 },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F {
                    x: x + w * 0.50,
                    y: y + h * 0.88,
                },
                D2D_POINT_2F {
                    x: x + w * 0.96,
                    y: y + h * 0.88,
                },
                &brush,
                sw,
                &stroke,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_app_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cache_key: &str,
    exec_path: &str,
    icon_path: &str,
    aumid: Option<&str>,
    hwnd_raw: isize,
    icon_rect: [f32; 4],
    accent: [f32; 4],
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    if exec_path == "miniglass://settings" {
        draw_miniglass_lens_icon(ctx, icon_rect, accent);
        return;
    }

    if !icon_cache.contains_key(cache_key) {
        let effective_aumid = aumid.or_else(|| extract_aumid_from_exec_path(exec_path));
        let mut resolved = effective_aumid
            .and_then(|id| extract_store_app_icon_bgra(id, 64))
            .and_then(|data| create_bitmap_from_bgra(ctx, data.width, data.height, &data.bgra));
        if resolved.is_none() {
            resolved = extract_window_hicon(hwnd_raw, exec_path, icon_path)
                .and_then(|ext| create_bitmap_from_hicon(ctx, ext.hicon));
        }
        // Always cache even negative lookups (`None`) so Store/protected apps never re-query every frame.
        icon_cache.insert(cache_key.to_string(), resolved);
    }

    if let Some(Some(bmp)) = icon_cache.get(cache_key) {
        unsafe {
            ctx.DrawBitmap(
                bmp,
                Some(&D2D_RECT_F {
                    left: icon_rect[0],
                    top: icon_rect[1],
                    right: icon_rect[0] + icon_rect[2],
                    bottom: icon_rect[1] + icon_rect[3],
                }),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
    } else if exec_path.eq_ignore_ascii_case("wt.exe") {
        draw_dock_terminal_icon(ctx, d2d_factory, icon_rect, accent);
    } else {
        draw_app_icon_fallback(ctx, icon_rect, [accent[0], accent[1], accent[2], 0.86]);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_app_slot(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    position: DockPosition,
    cap_bounds: [f32; 4],
    slot: [f32; 4],
    base_sz: f32,
    strip_active: bool,
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    cache_key: &str,
    exec_path: &str,
    icon_path: &str,
    aumid: Option<&str>,
    hwnd_raw: isize,
    is_running: bool,
    is_foreground: bool,
    force_lift_scale: Option<f32>,
    accent: [f32; 4],
    text_sec: [f32; 4],
    hover_bg: [f32; 4],
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let is_vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    let slot_cx = slot[0] + slot[2] * 0.5;
    let slot_cy = slot[1] + slot[3] * 0.5;

    let hovered = force_lift_scale.is_some() || pt_in_rect(cursor_dip, slot);
    let h_t = step_hover(hover_weights, cache_key, hovered, dt, any_animating);

    let target_scale = if let Some(forced) = force_lift_scale {
        forced
    } else if strip_active {
        if let Some([cx, cy]) = cursor_dip {
            let dist = if is_vertical { cy - slot_cy } else { cx - slot_cx };
            hover_magnification_factor(dist, 64.0, max_mag)
        } else {
            1.0
        }
    } else {
        1.0
    };
    let scale_t = step_scale(
        hover_weights,
        &format!("sc:{cache_key}"),
        target_scale,
        dt,
        any_animating,
    );

    let sz = base_sz * scale_t;
    let lift = 2.0 * h_t;
    let (icon_x, icon_y) = match position {
        DockPosition::Bottom => (slot_cx - sz * 0.5, slot_cy - sz * 0.5 - lift),
        DockPosition::Top => (slot_cx - sz * 0.5, slot_cy - sz * 0.5 + lift),
        DockPosition::Left => (slot_cx - sz * 0.5 + lift, slot_cy - sz * 0.5),
        DockPosition::Right => (slot_cx - sz * 0.5 - lift, slot_cy - sz * 0.5),
    };
    let icon_rect = [icon_x, icon_y, sz, sz];

    if h_t > 0.01 {
        let aura_sz = (sz + 6.0).min(slot[2].min(slot[3]) + 2.0).min(42.0);
        let aura_cx = icon_x + sz * 0.5;
        let aura_cy = icon_y + sz * 0.5;
        draw_glass_pill(
            ctx,
            [
                aura_cx - aura_sz * 0.5,
                aura_cy - aura_sz * 0.5,
                aura_sz,
                aura_sz,
            ],
            11.0,
            [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * 0.85 * h_t],
            [accent[0], accent[1], accent[2], 0.25 * h_t],
            0.75,
        );
    }

    draw_app_icon(
        ctx,
        d2d_factory,
        cache_key,
        exec_path,
        icon_path,
        aumid,
        hwnd_raw,
        icon_rect,
        accent,
        icon_cache,
    );

    if is_running && force_lift_scale.is_none() {
        let dot_len = if is_foreground { 10.0 } else { 4.5 };
        let dot_col = if is_foreground {
            accent
        } else {
            [text_sec[0], text_sec[1], text_sec[2], 0.72]
        };
        let dot_rect = match position {
            DockPosition::Bottom => [
                slot_cx - dot_len * 0.5,
                cap_bounds[1] + cap_bounds[3] - 5.2,
                dot_len,
                2.5,
            ],
            DockPosition::Top => [slot_cx - dot_len * 0.5, cap_bounds[1] + 2.7, dot_len, 2.5],
            DockPosition::Left => [cap_bounds[0] + 2.7, slot_cy - dot_len * 0.5, 2.5, dot_len],
            DockPosition::Right => [
                cap_bounds[0] + cap_bounds[2] - 5.2,
                slot_cy - dot_len * 0.5,
                2.5,
                dot_len,
            ],
        };
        draw_glass_pill(ctx, dot_rect, 1.25, dot_col, [0.0; 4], 0.0);
    }
}

fn draw_status_dot(ctx: &ID2D1DeviceContext, cx: f32, cy: f32, diameter: f32, color: [f32; 4]) {
    let r = diameter * 0.5;
    draw_glass_pill(
        ctx,
        [cx - r, cy - r, diameter, diameter],
        r,
        color,
        [0.0; 4],
        0.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_h(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    w: &DockWidgetConfig,
    r: [f32; 4],
    center_y: f32,
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    album_bmp: Option<&ID2D1Bitmap1>,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    connectivity: &ConnectivitySnapshot,
    battery_mode: crate::widgets_render::BatteryPillMode,
    battery_pulse: f32,
    audio: &AudioStatus,
    now_str: &(String, String),
    alarm_lbl: Option<&str>,
    alarm_active: bool,
    cursor_dip: Option<[f32; 2]>,
    dt: f32,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let hover_bg = surface_fill(tokens, 0.14);

    match w.kind {
        DockWidgetKind::Launcher => {
            let h_win = step_hover(
                hover_weights,
                "launcher",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if h_win > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.5,
                    [accent[0], accent[1], accent[2], 0.16 * h_win],
                    [accent[0], accent[1], accent[2], 0.32 * h_win],
                    0.8,
                );
            }
            draw_win11_logo(ctx, r, 1.0 + 0.08 * h_win);
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Launcher,
            });
        }
        DockWidgetKind::AppsStrip => {}
        DockWidgetKind::TrayOverflow => {
            let open = hover_weights.get("_tray_flyout_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                "tray_overflow",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, r, 9.0, fill, border, if open { 0.8 } else { 0.0 });
            }
            let chev_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                    0.92,
                ]
            };
            draw_tray_chevron_icon(
                ctx,
                d2d_factory,
                [r[0] + 4.0, center_y - 10.0, 20.0, 20.0],
                open,
                chev_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::TrayOverflow {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::TraySettings => {
            let h = step_hover(
                hover_weights,
                "settings",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            let gear_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                0.92,
            ];
            draw_gear_icon(
                ctx,
                d2d_factory,
                [r[0] + 4.0, center_y - 12.0, 24.0, 24.0],
                gear_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Settings {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Power => {
            let open = hover_weights.get("_power_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("power:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, r, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let pwr_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.55 + 0.45 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.55 + 0.45 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.55 + 0.45 * h),
                    0.94,
                ]
            };
            draw_power_icon(
                ctx,
                d2d_factory,
                [r[0] + 6.0, center_y - 10.0, 20.0, 20.0],
                pwr_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Power {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Clock => {
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.0,
                [r[0], r[1], r[2], 18.0],
                13.0,
                600,
                text_pri,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.1,
                [r[0], r[1] + 16.5, r[2], 14.0],
                9.5,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Clock {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::AlarmsTimers => {
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if let Some(lbl) = alarm_lbl {
                let fill_a = if alarm_active { 0.19 + 0.08 * h } else { 0.10 + 0.08 * h };
                draw_glass_pill(
                    ctx,
                    r,
                    12.5,
                    [accent[0], accent[1], accent[2], fill_a],
                    [accent[0], accent[1], accent[2], if alarm_active { 0.42 } else { 0.22 }],
                    0.75,
                );
                draw_timer_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + 7.0, center_y - 7.0, 14.0, 14.0],
                    accent,
                );
                draw_text_vcenter(
                    ctx,
                    dwrite,
                    lbl,
                    [r[0] + 23.0, r[1], (r[2] - 26.0).max(20.0), r[3]],
                    10.5,
                    600,
                    text_pri,
                    false,
                );
            } else {
                if h > 0.01 {
                    draw_glass_pill(
                        ctx,
                        r,
                        10.0,
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_timer_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + (r[2] - 16.0) * 0.5, center_y - 8.0, 16.0, 16.0],
                    text_sec,
                );
            }
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::AlarmsTimers {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Weather => {
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            draw_weather_pill_h(ctx, dwrite, d2d_factory, r, weather, tokens, accent, h);
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Weather {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::QuickControls => {
            let h = step_hover(
                hover_weights,
                "volume",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            let lbl = if audio.muted {
                "Mute".to_string()
            } else {
                format!("{}%", audio.volume_percent.round() as i32)
            };
            let lbl_w = measure_text_width(dwrite, &lbl, 10.5, 500);
            let icon_w = 16.0;
            let gap = 4.5;
            let group_w = icon_w + gap + lbl_w;
            let start_x = r[0] + (r[2] - group_w).max(4.0) * 0.5;
            draw_speaker_icon(
                ctx,
                d2d_factory,
                [start_x, center_y - 8.0, icon_w, 16.0],
                text_pri,
                audio.muted,
            );
            draw_text_vcenter(
                ctx,
                dwrite,
                &lbl,
                [
                    start_x + icon_w + gap,
                    r[1],
                    (lbl_w + 4.0).min(r[2] - icon_w - gap),
                    r[3],
                ],
                10.5,
                500,
                text_pri,
                false,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::VolumeMute {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Battery => {
            if battery_widget_has_content(cfg, battery) && r[2] > 1.0 {
                let h = step_hover(
                    hover_weights,
                    &format!("batt:{}", w.id),
                    pt_in_rect(cursor_dip, r),
                    dt,
                    any_animating,
                );
                draw_battery_pill_h(
                    ctx,
                    dwrite,
                    d2d_factory,
                    r,
                    cfg,
                    battery,
                    battery_mode,
                    tokens,
                    accent,
                    h,
                    battery_pulse,
                );
                hits.push(DockHitZone {
                    rect: r,
                    kind: HitAction::Battery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery && r[2] > 1.0 {
                let open = hover_weights
                    .get("_sys_batt_popup_open")
                    .copied()
                    .unwrap_or(0.0)
                    > 0.5;
                let h = step_hover(
                    hover_weights,
                    &format!("sys_batt:{}", w.id),
                    pt_in_rect(cursor_dip, r),
                    dt,
                    any_animating,
                );
                if open || h > 0.01 {
                    let fill = if open {
                        [accent[0], accent[1], accent[2], 0.20]
                    } else {
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                    };
                    let border = if open {
                        [accent[0], accent[1], accent[2], 0.40]
                    } else {
                        [0.0; 4]
                    };
                    draw_glass_pill(ctx, r, 10.0, fill, border, if open { 0.75 } else { 0.0 });
                }
                let meter_r = [r[0] + 6.0, center_y - 6.0, 20.0, 12.0];
                draw_battery_meter(
                    ctx,
                    d2d_factory,
                    meter_r,
                    system_battery.percent,
                    system_battery.is_charging,
                    false,
                    20,
                    10,
                    tokens,
                    accent,
                    1.0,
                );
                if system_battery.is_charging {
                    draw_charging_bolt_icon(
                        ctx,
                        d2d_factory,
                        [meter_r[0] + 5.0, meter_r[1] + 2.0, 8.0, 8.0],
                        [1.0, 1.0, 1.0, 0.96],
                    );
                }
                let pct_col = if !system_battery.is_charging && system_battery.percent <= 20 {
                    battery_status_color(
                        system_battery.percent,
                        false,
                        false,
                        20,
                        10,
                        tokens,
                        accent,
                        1.0,
                    )
                } else {
                    text_pri
                };
                draw_text(
                    ctx,
                    dwrite,
                    &format!("{}%", system_battery.percent),
                    [r[0] + 28.0, center_y - 7.5, 26.0, 15.0],
                    9.8,
                    600,
                    pct_col,
                    false,
                    true,
                );
                hits.push(DockHitZone {
                    rect: r,
                    kind: HitAction::SystemBattery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::Connectivity => {
            let open = hover_weights.get("_conn_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("conn:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.20]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.40]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, r, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let muted_col = [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.45];
            let net_rect = [r[0] + 6.0, center_y - 8.5, 17.0, 17.0];
            match connectivity.primary_network {
                NetworkKind::Ethernet => {
                    draw_ethernet_icon(ctx, d2d_factory, net_rect, true, text_pri);
                }
                NetworkKind::Wifi => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        connectivity.wifi.signal_percent,
                        true,
                        true,
                        text_pri,
                        muted_col,
                    );
                }
                NetworkKind::Disconnected => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        0,
                        false,
                        connectivity.wifi.adapter_present && connectivity.wifi.enabled,
                        text_pri,
                        muted_col,
                    );
                }
            }
            let bt_rect = [r[0] + 30.0, center_y - 8.5, 17.0, 17.0];
            let bt_connected = connectivity.bluetooth.devices.iter().any(|d| d.connected);
            draw_bluetooth_icon(
                ctx,
                d2d_factory,
                bt_rect,
                connectivity.bluetooth.adapter_present && connectivity.bluetooth.enabled,
                bt_connected,
                text_pri,
                accent,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Connectivity {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::HardwareStats => {
            let font_sz = 10.5;
            let cpu_val = format!("{:.0}%", hw.cpu_percent);
            let (dot_col, lbl2, val2) = match (hw.gpu_percent, hw.gpu_temp_c) {
                (_, Some(t)) => {
                    let c = if t >= 78 {
                        [0.98, 0.45, 0.42, 0.95]
                    } else {
                        [0.35, 0.88, 0.65, 0.95]
                    };
                    (c, "GPU", format!("{t}°"))
                }
                _ => (
                    [0.52, 0.80, 0.98, 0.92],
                    "RAM",
                    format!("{:.0}%", hw.ram_percent),
                ),
            };

            let dot_d = 5.5;
            let dot_gap = 5.0;
            let kv_gap = 4.0;
            let cluster_gap = 12.0;

            let w_cpu_lbl = measure_text_width(dwrite, "CPU", font_sz, 500);
            let w_cpu_val = measure_text_width(dwrite, &cpu_val, font_sz, 600);
            let w_gpu_lbl = measure_text_width(dwrite, lbl2, font_sz, 500);
            let w_gpu_val = measure_text_width(dwrite, &val2, font_sz, 600);

            let total_w = dot_d
                + dot_gap
                + w_cpu_lbl
                + kv_gap
                + w_cpu_val
                + cluster_gap
                + dot_d
                + dot_gap
                + w_gpu_lbl
                + kv_gap
                + w_gpu_val;
            let mut sx = r[0] + (r[2] - total_w) * 0.5;
            let dot_y = center_y + 0.5;

            draw_status_dot(ctx, sx + dot_d * 0.5, dot_y, dot_d, accent);
            sx += dot_d + dot_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                "CPU",
                [sx, r[1], w_cpu_lbl + 2.0, r[3]],
                font_sz,
                500,
                text_sec,
                false,
            );
            sx += w_cpu_lbl + kv_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                &cpu_val,
                [sx, r[1], w_cpu_val + 2.0, r[3]],
                font_sz,
                600,
                text_pri,
                false,
            );
            sx += w_cpu_val + cluster_gap;

            draw_status_dot(ctx, sx + dot_d * 0.5, dot_y, dot_d, dot_col);
            sx += dot_d + dot_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                lbl2,
                [sx, r[1], w_gpu_lbl + 2.0, r[3]],
                font_sz,
                500,
                text_sec,
                false,
            );
            sx += w_gpu_lbl + kv_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                &val2,
                [sx, r[1], w_gpu_val + 2.0, r[3]],
                font_sz,
                600,
                text_pri,
                false,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::HardwareStats {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::MediaLyrics => {
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::MediaWidgetZone {
                    widget_id: w.id.clone(),
                },
            });
            let ctrl_x = if media.active && !media.title.is_empty() && r[2] >= 135.0 {
                let art_sz = 22.0;
                let art_r = [r[0] + 2.0, center_y - art_sz * 0.5, art_sz, art_sz];
                draw_rounded_album_art(
                    ctx,
                    d2d_factory,
                    art_r,
                    6.0,
                    tokens,
                    accent,
                    album_bmp,
                    media.is_playing,
                );
                let txt_x = art_r[0] + art_sz + 7.0;
                let text_w = (r[2] - 78.0 - (txt_x - r[0])).max(76.0);
                let title = truncate_str(&media.title, if lyric.is_some() { 22 } else { 16 });
                let sub = lyric
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| (truncate_str(l, 26), accent))
                    .or_else(|| {
                        (!media.artist.trim().is_empty())
                            .then(|| (truncate_str(&media.artist, 22), text_sec))
                    });
                if let Some((sub_txt, sub_col)) = sub {
                    draw_text(
                        ctx,
                        dwrite,
                        &title,
                        [txt_x, r[1] + 1.0, text_w, 15.0],
                        10.4,
                        600,
                        text_pri,
                        false,
                        false,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        &sub_txt,
                        [txt_x, r[1] + 15.5, text_w, 14.0],
                        9.2,
                        500,
                        sub_col,
                        false,
                        false,
                    );
                } else {
                    draw_text_vcenter(
                        ctx,
                        dwrite,
                        &title,
                        [txt_x, r[1], text_w, r[3]],
                        10.8,
                        500,
                        text_pri,
                        false,
                    );
                }
                r[0] + r[2] - 75.0
            } else {
                r[0] + 1.0
            };

            let prev_r = [ctrl_x, center_y - 13.0, 22.0, 26.0];
            let play_r = [ctrl_x + 24.0, center_y - 13.0, 26.0, 26.0];
            let next_r = [ctrl_x + 52.0, center_y - 13.0, 22.0, 26.0];

            let hp = step_hover(
                hover_weights,
                "m_prev",
                pt_in_rect(cursor_dip, prev_r),
                dt,
                any_animating,
            );
            let hl = step_hover(
                hover_weights,
                "m_play",
                pt_in_rect(cursor_dip, play_r),
                dt,
                any_animating,
            );
            let hn = step_hover(
                hover_weights,
                "m_next",
                pt_in_rect(cursor_dip, next_r),
                dt,
                any_animating,
            );
            if hp > 0.01 {
                draw_glass_pill(
                    ctx,
                    prev_r,
                    8.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hp],
                    [0.0; 4],
                    0.0,
                );
            }
            let play_alpha = if media.is_playing {
                0.13 + 0.10 * hl
            } else {
                0.06 + 0.10 * hl
            };
            draw_glass_pill(
                ctx,
                play_r,
                9.0,
                [accent[0], accent[1], accent[2], play_alpha],
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if media.is_playing { 0.24 } else { 0.0 },
                ],
                0.7,
            );
            if hn > 0.01 {
                draw_glass_pill(
                    ctx,
                    next_r,
                    8.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hn],
                    [0.0; 4],
                    0.0,
                );
            }

            draw_media_glyph(ctx, d2d_factory, prev_r, MediaGlyph::Prev, text_sec);
            draw_media_glyph(
                ctx,
                d2d_factory,
                play_r,
                if media.is_playing {
                    MediaGlyph::Pause
                } else {
                    MediaGlyph::Play
                },
                if media.is_playing { accent } else { text_pri },
            );
            draw_media_glyph(ctx, d2d_factory, next_r, MediaGlyph::Next, text_sec);

            hits.push(DockHitZone {
                rect: prev_r,
                kind: HitAction::MediaPrev,
            });
            hits.push(DockHitZone {
                rect: play_r,
                kind: HitAction::MediaPlayPause,
            });
            hits.push(DockHitZone {
                rect: next_r,
                kind: HitAction::MediaNext,
            });
        }
        DockWidgetKind::CustomButton => {
            let h = step_hover(
                hover_weights,
                &format!("cb:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            draw_glass_pill(
                ctx,
                r,
                10.0,
                [
                    hover_bg[0],
                    hover_bg[1],
                    hover_bg[2],
                    hover_bg[3] * (0.45 + 0.55 * h),
                ],
                [accent[0], accent[1], accent[2], 0.22 * h],
                0.7,
            );
            let has_lbl = !w.label.trim().is_empty();
            let icon_r = if has_lbl {
                [r[0] + 6.0, center_y - 9.0, 18.0, 18.0]
            } else {
                [r[0] + (r[2] - 20.0) * 0.5, center_y - 10.0, 20.0, 20.0]
            };
            if !w.icon_path.trim().is_empty()
                || (!w.command.trim().is_empty() && !w.command.contains("://"))
            {
                let ckey = format!("cb:{}:{}:{}", w.id, w.command, w.icon_path);
                draw_app_icon(
                    ctx,
                    d2d_factory,
                    &ckey,
                    &w.command,
                    &w.icon_path,
                    None,
                    0,
                    icon_r,
                    accent,
                    icon_cache,
                );
            } else {
                draw_external_icon(ctx, d2d_factory, icon_r, accent);
            }
            if has_lbl {
                draw_text_vcenter(
                    ctx,
                    dwrite,
                    &truncate_str(w.label.trim(), 7),
                    [r[0] + 27.0, r[1], (r[2] - 31.0).max(20.0), r[3]],
                    10.2,
                    500,
                    text_pri,
                    false,
                );
            }
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::CustomButton {
                    widget_id: w.id.clone(),
                    command: w.command.clone(),
                    args: w.args.clone(),
                },
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_v(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    w: &DockWidgetConfig,
    r: [f32; 4],
    cap_x: f32,
    cap_w: f32,
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    connectivity: &ConnectivitySnapshot,
    battery_pulse: f32,
    audio: &AudioStatus,
    now_str: &(String, String),
    alarm_lbl: Option<&str>,
    alarm_active: bool,
    cursor_dip: Option<[f32; 2]>,
    dt: f32,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let hover_bg = surface_fill(tokens, 0.14);
    let center_x = cap_x + cap_w * 0.5;
    let top = r[1];

    match w.kind {
        DockWidgetKind::Launcher => {
            let orb_rect = [center_x - 17.0, top, 34.0, 34.0];
            let h_win = step_hover(
                hover_weights,
                "launcher",
                pt_in_rect(cursor_dip, orb_rect),
                dt,
                any_animating,
            );
            if h_win > 0.01 {
                draw_glass_pill(
                    ctx,
                    orb_rect,
                    10.5,
                    [accent[0], accent[1], accent[2], 0.16 * h_win],
                    [accent[0], accent[1], accent[2], 0.30 * h_win],
                    0.8,
                );
            }
            draw_win11_logo(ctx, orb_rect, 1.0 + 0.08 * h_win);
            hits.push(DockHitZone {
                rect: orb_rect,
                kind: HitAction::Launcher,
            });
        }
        DockWidgetKind::AppsStrip => {}
        DockWidgetKind::TrayOverflow => {
            let open = hover_weights.get("_tray_flyout_open").copied().unwrap_or(0.0) > 0.5;
            let btn = [center_x - 14.0, top, 28.0, 28.0];
            let h = step_hover(
                hover_weights,
                "tray_overflow",
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, btn, 9.0, fill, border, if open { 0.8 } else { 0.0 });
            }
            let chev_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                    0.92,
                ]
            };
            draw_tray_chevron_icon(
                ctx,
                d2d_factory,
                [center_x - 10.0, top + 4.0, 20.0, 20.0],
                open,
                chev_col,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::TrayOverflow {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::TraySettings => {
            let btn = [center_x - 16.0, top, 32.0, 32.0];
            let h = step_hover(
                hover_weights,
                "settings",
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    btn,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            let gear_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                0.92,
            ];
            draw_gear_icon(
                ctx,
                d2d_factory,
                [center_x - 12.0, top + 4.0, 24.0, 24.0],
                gear_col,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::Settings {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Power => {
            let btn = [center_x - 16.0, top, 32.0, 32.0];
            let open = hover_weights.get("_power_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("power:{}", w.id),
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, btn, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let pwr_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.55 + 0.45 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.55 + 0.45 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.55 + 0.45 * h),
                    0.94,
                ]
            };
            draw_power_icon(
                ctx,
                d2d_factory,
                [center_x - 10.0, top + 6.0, 20.0, 20.0],
                pwr_col,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::Power {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Clock => {
            let cr = [cap_x + 4.0, top, cap_w - 8.0, 31.0];
            let time_size = if now_str.0.len() > 5 { 10.0 } else { 12.5 };
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.0,
                [cr[0], cr[1], cr[2], 17.0],
                time_size,
                600,
                text_pri,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.1,
                [cr[0], cr[1] + 16.0, cr[2], 14.0],
                9.0,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: cr,
                kind: HitAction::Clock {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::AlarmsTimers => {
            let ar = [cap_x + 6.0, top, cap_w - 12.0, r[3]];
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, ar),
                dt,
                any_animating,
            );
            if let Some(lbl) = alarm_lbl {
                draw_glass_pill(
                    ctx,
                    ar,
                    11.0,
                    [accent[0], accent[1], accent[2], if alarm_active { 0.19 } else { 0.11 }],
                    [accent[0], accent[1], accent[2], 0.34],
                    0.75,
                );
                draw_text_centered(ctx, dwrite, lbl, ar, 9.5, 600, text_pri);
            } else {
                if h > 0.01 {
                    draw_glass_pill(
                        ctx,
                        ar,
                        9.0,
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_timer_icon(
                    ctx,
                    d2d_factory,
                    [center_x - 7.0, top + (r[3] - 14.0) * 0.5, 14.0, 14.0],
                    text_sec,
                );
            }
            hits.push(DockHitZone {
                rect: ar,
                kind: HitAction::AlarmsTimers {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Weather => {
            let wr = [cap_x + 5.0, top, cap_w - 10.0, r[3]];
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, wr),
                dt,
                any_animating,
            );
            draw_weather_pill_v(ctx, dwrite, d2d_factory, wr, weather, tokens, accent, h);
            hits.push(DockHitZone {
                rect: wr,
                kind: HitAction::Weather {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::QuickControls => {
            let vr = [center_x - 19.0, top, 38.0, 34.0];
            let h = step_hover(
                hover_weights,
                "volume",
                pt_in_rect(cursor_dip, vr),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    vr,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            draw_speaker_icon(
                ctx,
                d2d_factory,
                [center_x - 8.5, top + 2.0, 17.0, 16.0],
                text_pri,
                audio.muted,
            );
            let lbl = if audio.muted {
                "Mute".to_string()
            } else {
                format!("{}%", audio.volume_percent.round() as i32)
            };
            draw_text_centered(
                ctx,
                dwrite,
                &lbl,
                [cap_x + 4.0, top + 18.0, cap_w - 8.0, 14.0],
                9.2,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: vr,
                kind: HitAction::VolumeMute {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Battery => {
            if battery_widget_has_content(cfg, battery) && r[3] > 1.0 {
                let br = [cap_x + 5.0, top, cap_w - 10.0, r[3]];
                let h = step_hover(
                    hover_weights,
                    &format!("batt:{}", w.id),
                    pt_in_rect(cursor_dip, br),
                    dt,
                    any_animating,
                );
                draw_battery_pill_v(
                    ctx,
                    dwrite,
                    d2d_factory,
                    br,
                    cfg,
                    battery,
                    tokens,
                    accent,
                    h,
                    battery_pulse,
                );
                hits.push(DockHitZone {
                    rect: br,
                    kind: HitAction::Battery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery && r[3] > 1.0 {
                let br = [cap_x + 5.0, top, cap_w - 10.0, r[3]];
                let open = hover_weights
                    .get("_sys_batt_popup_open")
                    .copied()
                    .unwrap_or(0.0)
                    > 0.5;
                let h = step_hover(
                    hover_weights,
                    &format!("sys_batt:{}", w.id),
                    pt_in_rect(cursor_dip, br),
                    dt,
                    any_animating,
                );
                if open || h > 0.01 {
                    let fill = if open {
                        [accent[0], accent[1], accent[2], 0.20]
                    } else {
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                    };
                    let border = if open {
                        [accent[0], accent[1], accent[2], 0.40]
                    } else {
                        [0.0; 4]
                    };
                    draw_glass_pill(ctx, br, 10.0, fill, border, if open { 0.75 } else { 0.0 });
                }
                let meter_r = [center_x - 10.0, top + 5.0, 20.0, 11.0];
                draw_battery_meter(
                    ctx,
                    d2d_factory,
                    meter_r,
                    system_battery.percent,
                    system_battery.is_charging,
                    false,
                    20,
                    10,
                    tokens,
                    accent,
                    1.0,
                );
                if system_battery.is_charging {
                    draw_charging_bolt_icon(
                        ctx,
                        d2d_factory,
                        [meter_r[0] + 5.0, meter_r[1] + 1.5, 8.0, 8.0],
                        [1.0, 1.0, 1.0, 0.96],
                    );
                }
                let pct_col = if !system_battery.is_charging && system_battery.percent <= 20 {
                    battery_status_color(
                        system_battery.percent,
                        false,
                        false,
                        20,
                        10,
                        tokens,
                        accent,
                        1.0,
                    )
                } else {
                    text_pri
                };
                draw_text_centered(
                    ctx,
                    dwrite,
                    &format!("{}%", system_battery.percent),
                    [br[0], top + 18.0, br[2], 12.0],
                    9.2,
                    600,
                    pct_col,
                );
                hits.push(DockHitZone {
                    rect: br,
                    kind: HitAction::SystemBattery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::Connectivity => {
            let cr = [center_x - 21.0, top, 42.0, 32.0];
            let open = hover_weights.get("_conn_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("conn:{}", w.id),
                pt_in_rect(cursor_dip, cr),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.20]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.40]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, cr, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let muted_col = [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.45];
            let net_rect = [center_x - 16.5, top + 8.0, 15.0, 15.0];
            match connectivity.primary_network {
                NetworkKind::Ethernet => {
                    draw_ethernet_icon(ctx, d2d_factory, net_rect, true, text_pri);
                }
                NetworkKind::Wifi => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        connectivity.wifi.signal_percent,
                        true,
                        true,
                        text_pri,
                        muted_col,
                    );
                }
                NetworkKind::Disconnected => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        0,
                        false,
                        connectivity.wifi.adapter_present && connectivity.wifi.enabled,
                        text_pri,
                        muted_col,
                    );
                }
            }
            let bt_rect = [center_x + 2.0, top + 8.0, 15.0, 15.0];
            let bt_connected = connectivity.bluetooth.devices.iter().any(|d| d.connected);
            draw_bluetooth_icon(
                ctx,
                d2d_factory,
                bt_rect,
                connectivity.bluetooth.adapter_present && connectivity.bluetooth.enabled,
                bt_connected,
                text_pri,
                accent,
            );
            hits.push(DockHitZone {
                rect: cr,
                kind: HitAction::Connectivity {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::HardwareStats => {
            let row1 = [cap_x + 7.0, top, cap_w - 14.0, 15.0];
            let row2 = [cap_x + 7.0, top + 16.0, cap_w - 14.0, 15.0];
            draw_text_vcenter(ctx, dwrite, "CPU", row1, 8.8, 500, text_sec, false);
            draw_text_vcenter(
                ctx,
                dwrite,
                &format!("{:.0}%", hw.cpu_percent),
                row1,
                8.8,
                600,
                text_pri,
                true,
            );
            let (lbl2, val2, col2) = match hw.gpu_temp_c {
                Some(t) => {
                    let c = if t >= 78 {
                        [0.98, 0.45, 0.42, 0.95]
                    } else {
                        [0.35, 0.88, 0.65, 0.95]
                    };
                    ("GPU", format!("{t}°"), c)
                }
                None => (
                    "RAM",
                    format!("{:.0}%", hw.ram_percent),
                    [0.52, 0.80, 0.98, 0.92],
                ),
            };
            draw_text_vcenter(ctx, dwrite, lbl2, row2, 8.8, 500, col2, false);
            draw_text_vcenter(ctx, dwrite, &val2, row2, 8.8, 600, text_pri, true);
            hits.push(DockHitZone {
                rect: [cap_x + 4.0, top, cap_w - 8.0, 32.0],
                kind: HitAction::HardwareStats {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::MediaLyrics => {
            let mr = [cap_x + 4.0, top, cap_w - 8.0, 44.0];
            hits.push(DockHitZone {
                rect: mr,
                kind: HitAction::MediaWidgetZone {
                    widget_id: w.id.clone(),
                },
            });
            let play_r = [center_x - 19.0, top, 38.0, 22.0];
            let prev_r = [center_x - 19.0, top + 24.0, 18.0, 18.0];
            let next_r = [center_x + 1.0, top + 24.0, 18.0, 18.0];

            let hl = step_hover(
                hover_weights,
                "m_play",
                pt_in_rect(cursor_dip, play_r),
                dt,
                any_animating,
            );
            let hp = step_hover(
                hover_weights,
                "m_prev",
                pt_in_rect(cursor_dip, prev_r),
                dt,
                any_animating,
            );
            let hn = step_hover(
                hover_weights,
                "m_next",
                pt_in_rect(cursor_dip, next_r),
                dt,
                any_animating,
            );
            let play_fill_alpha = if media.is_playing {
                0.15 + 0.10 * hl
            } else {
                0.08 + 0.08 * hl
            };
            draw_glass_pill(
                ctx,
                play_r,
                9.0,
                [accent[0], accent[1], accent[2], play_fill_alpha],
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if media.is_playing { 0.30 } else { 0.14 },
                ],
                0.7,
            );
            draw_media_glyph(
                ctx,
                d2d_factory,
                play_r,
                if media.is_playing {
                    MediaGlyph::Pause
                } else {
                    MediaGlyph::Play
                },
                if media.is_playing { accent } else { text_pri },
            );
            if hp > 0.01 {
                draw_glass_pill(
                    ctx,
                    prev_r,
                    6.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hp],
                    [0.0; 4],
                    0.0,
                );
            }
            if hn > 0.01 {
                draw_glass_pill(
                    ctx,
                    next_r,
                    6.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hn],
                    [0.0; 4],
                    0.0,
                );
            }
            let skip_col = [text_pri[0], text_pri[1], text_pri[2], 0.72];
            draw_media_glyph(ctx, d2d_factory, prev_r, MediaGlyph::Prev, skip_col);
            draw_media_glyph(ctx, d2d_factory, next_r, MediaGlyph::Next, skip_col);

            hits.push(DockHitZone {
                rect: play_r,
                kind: HitAction::MediaPlayPause,
            });
            hits.push(DockHitZone {
                rect: prev_r,
                kind: HitAction::MediaPrev,
            });
            hits.push(DockHitZone {
                rect: next_r,
                kind: HitAction::MediaNext,
            });
        }
        DockWidgetKind::CustomButton => {
            let br = [center_x - 16.0, top, 32.0, 32.0];
            let h = step_hover(
                hover_weights,
                &format!("cb:{}", w.id),
                pt_in_rect(cursor_dip, br),
                dt,
                any_animating,
            );
            draw_glass_pill(
                ctx,
                br,
                10.0,
                [
                    hover_bg[0],
                    hover_bg[1],
                    hover_bg[2],
                    hover_bg[3] * (0.45 + 0.55 * h),
                ],
                [accent[0], accent[1], accent[2], 0.22 * h],
                0.7,
            );
            let icon_r = [br[0] + 6.0, br[1] + 6.0, 20.0, 20.0];
            if !w.icon_path.trim().is_empty()
                || (!w.command.trim().is_empty() && !w.command.contains("://"))
            {
                let ckey = format!("cb:{}:{}:{}", w.id, w.command, w.icon_path);
                draw_app_icon(
                    ctx,
                    d2d_factory,
                    &ckey,
                    &w.command,
                    &w.icon_path,
                    None,
                    0,
                    icon_r,
                    accent,
                    icon_cache,
                );
            } else {
                draw_external_icon(ctx, d2d_factory, icon_r, accent);
            }
            hits.push(DockHitZone {
                rect: br,
                kind: HitAction::CustomButton {
                    widget_id: w.id.clone(),
                    command: w.command.clone(),
                    args: w.args.clone(),
                },
            });
        }
    }
}

fn compute_apps_strip_layout(
    apps_avail: f32,
    total_apps: usize,
    is_vertical: bool,
) -> (usize, f32, f32) {
    let default_step = 42.0f32;
    let min_step = if is_vertical { 32.0 } else { 30.0 };
    if total_apps == 0 || apps_avail < 16.0 {
        return (0, default_step, 1.0);
    }
    if (total_apps as f32) * default_step <= apps_avail + 1.0 {
        return (total_apps, default_step, 1.0);
    }
    let max_fit = ((apps_avail + 1.0) / min_step).floor().max(1.0) as usize;
    let visible_apps = total_apps.min(max_fit);
    let slot_step = (apps_avail / visible_apps as f32).clamp(min_step, default_step);
    let icon_scale = (slot_step / default_step).clamp(0.72, 1.0);
    (visible_apps, slot_step, icon_scale)
}

#[allow(clippy::too_many_arguments)]
fn draw_apps_strip(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    position: DockPosition,
    cap_bounds: [f32; 4],
    mut cur: f32,
    apps_limit: f32,
    is_vertical: bool,
    mcfg: &DockMonitorConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    pinned: &[PinnedApp],
    all_running: &[RunningWindow],
    unpinned_running: &[&RunningWindow],
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    drag_state: Option<&PinnedDragState>,
    last_pinned_slots: &mut Vec<[f32; 4]>,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) -> f32 {
    let apps_avail = (apps_limit - cur).max(0.0);
    let total_apps = pinned.len()
        + if mcfg.show_running_apps {
            unpinned_running.len()
        } else {
            0
        };
    let (visible_apps, slot_step, icon_scale) =
        compute_apps_strip_layout(apps_avail, total_apps, is_vertical);
    let slot_len = (slot_step - 2.0).max(20.0);
    let text_sec = tokens.text_secondary;
    let hover_bg = surface_fill(tokens, 0.14);
    let [cap_x, cap_y, cap_w, cap_h] = cap_bounds;

    let apps_strip_rect = if is_vertical {
        [cap_x, cur, cap_w, apps_avail]
    } else {
        [cur, cap_y, apps_avail, cap_h]
    };
    let strip_active = drag_state.is_none_or(|d| !d.active) && pt_in_rect(cursor_dip, apps_strip_rect);

    let active_drag = drag_state.filter(|d| d.active);
    let mut deferred_drag_draw: Option<(usize, &PinnedApp, [f32; 4])> = None;
    let mut drawn = 0usize;

    for (idx, app) in pinned.iter().enumerate() {
        if drawn >= visible_apps {
            break;
        }
        let base_slot = if is_vertical {
            [cap_x + 4.0, cur, cap_w - 8.0, slot_len]
        } else {
            [cur, cap_y + 3.0, slot_len, cap_h - 6.0]
        };
        last_pinned_slots.push(base_slot);

        let shift_slots = if let Some(ds) = active_drag {
            if idx == ds.from_index {
                deferred_drag_draw = Some((idx, app, base_slot));
                cur += slot_step;
                drawn += 1;
                continue;
            }
            if ds.from_index < ds.current_index && idx > ds.from_index && idx <= ds.current_index {
                -1.0
            } else if ds.from_index > ds.current_index
                && idx >= ds.current_index
                && idx < ds.from_index
            {
                1.0
            } else {
                0.0
            }
        } else {
            0.0
        };

        let target_offset = shift_slots * slot_step;
        let offset = step_smooth_val(
            hover_weights,
            &format!("drag_off:{}", app.id),
            target_offset,
            24.0,
            dt,
            any_animating,
        );
        let slot = if is_vertical {
            [base_slot[0], base_slot[1] + offset, base_slot[2], base_slot[3]]
        } else {
            [base_slot[0] + offset, base_slot[1], base_slot[2], base_slot[3]]
        };

        let matched_win = all_running
            .iter()
            .find(|w| app_matches_window(app, &w.exe_path, w.aumid.as_deref()));
        let win_hwnd = matched_win.map(|w| w.hwnd_raw).unwrap_or(0);
        let win_exe = matched_win
            .map(|w| w.exe_path.as_str())
            .unwrap_or(&app.exec_path);
        let win_aumid = matched_win
            .and_then(|w| w.aumid.as_deref())
            .or_else(|| extract_aumid_from_exec_path(&app.exec_path));
        let cache_key = format!("pin:{}:{}:{}", app.exec_path, app.args, app.icon_path);

        draw_app_slot(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            slot,
            (if is_vertical { 29.0 } else { 29.5 }) * icon_scale,
            strip_active,
            cursor_dip,
            max_mag,
            dt,
            &cache_key,
            win_exe,
            &app.icon_path,
            win_aumid,
            win_hwnd,
            matched_win.is_some(),
            matched_win.is_some_and(|w| w.is_foreground),
            None,
            accent,
            text_sec,
            hover_bg,
            icon_cache,
            hover_weights,
            any_animating,
        );
        hits.push(DockHitZone {
            rect: base_slot,
            kind: HitAction::PinnedApp {
                pinned_index: idx,
                id: app.id.clone(),
                name: app.name.clone(),
                exec: app.exec_path.clone(),
                args: app.args.clone(),
                icon_path: app.icon_path.clone(),
                running_hwnd: matched_win.map(|w| w.hwnd_raw),
                is_foreground: matched_win.is_some_and(|w| w.is_foreground),
                is_minimized: matched_win.is_some_and(|w| w.is_minimized),
            },
        });
        cur += slot_step;
        drawn += 1;
    }

    if mcfg.show_running_apps {
        for w in unpinned_running {
            if drawn >= visible_apps {
                break;
            }
            let slot = if is_vertical {
                [cap_x + 4.0, cur, cap_w - 8.0, slot_len]
            } else {
                [cur, cap_y + 3.0, slot_len, cap_h - 6.0]
            };
            let cache_key = format!("hwnd:{}", w.hwnd_raw);

            draw_app_slot(
                ctx,
                d2d_factory,
                position,
                cap_bounds,
                slot,
                28.5 * icon_scale,
                strip_active,
                cursor_dip,
                max_mag,
                dt,
                &cache_key,
                &w.exe_path,
                "",
                w.aumid.as_deref(),
                w.hwnd_raw,
                true,
                w.is_foreground,
                None,
                accent,
                text_sec,
                hover_bg,
                icon_cache,
                hover_weights,
                any_animating,
            );
            hits.push(DockHitZone {
                rect: slot,
                kind: HitAction::RunningWin {
                    hwnd: w.hwnd_raw,
                    title: w.title.clone(),
                    exe_path: w.exe_path.clone(),
                    aumid: w.aumid.clone(),
                },
            });
            cur += slot_step;
            drawn += 1;
        }
    }

    // Draw floating dragged icon on top
    if let (Some(ds), Some((_idx, app, orig_slot))) = (active_drag, deferred_drag_draw) {
        let drag_slot = if is_vertical {
            let cy = ds.current_dip[1].clamp(cap_y + 20.0, apps_limit - 20.0);
            [orig_slot[0], cy - orig_slot[3] * 0.5, orig_slot[2], orig_slot[3]]
        } else {
            let cx = ds.current_dip[0].clamp(cap_x + 20.0, apps_limit - 20.0);
            [cx - orig_slot[2] * 0.5, orig_slot[1], orig_slot[2], orig_slot[3]]
        };
        let cache_key = format!("pin:{}:{}:{}", app.exec_path, app.args, app.icon_path);
        draw_app_slot(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            drag_slot,
            (if is_vertical { 29.0 } else { 29.5 }) * icon_scale,
            false,
            cursor_dip,
            max_mag,
            dt,
            &cache_key,
            &app.exec_path,
            &app.icon_path,
            extract_aumid_from_exec_path(&app.exec_path),
            0,
            false,
            false,
            Some(1.16),
            accent,
            text_sec,
            hover_bg,
            icon_cache,
            hover_weights,
            any_animating,
        );
    }

    cur
}

#[allow(clippy::too_many_arguments)]
fn draw_dock_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    position: DockPosition,
    mcfg: &DockMonitorConfig,
    widgets: &[DockWidgetConfig],
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    album_bmp: Option<&ID2D1Bitmap1>,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    connectivity: &ConnectivitySnapshot,
    battery_pulse: f32,
    audio: &AudioStatus,
    now_str: &(String, String),
    pinned: &[PinnedApp],
    all_running: &[RunningWindow],
    unpinned_running: &[&RunningWindow],
    alarm_lbl: Option<&str>,
    alarm_active: bool,
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    drag_state: Option<&PinnedDragState>,
    last_pinned_slots: &mut Vec<[f32; 4]>,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let is_vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    let pad = SHADOW_PAD_DIP;
    let cap_x = pad;
    let cap_y = pad;
    let cap_w = (dip_w - pad * 2.0).max(20.0);
    let cap_h = (dip_h - pad * 2.0).max(20.0);
    if (is_vertical && cap_w > cap_h) || (!is_vertical && cap_h > cap_w) {
        return;
    }
    let div_col = hairline_color(tokens, 0.17);
    let cap_bounds = [cap_x, cap_y, cap_w, cap_h];

    let include_widget = |w: &&DockWidgetConfig, zone: DockZone| {
        w.visible
            && w.zone == zone
            && w.kind != DockWidgetKind::AppsStrip
            && (w.kind != DockWidgetKind::Battery || battery_widget_has_content(cfg, battery))
            && (w.kind != DockWidgetKind::SystemBattery || system_battery.has_battery)
    };
    let left_widgets: Vec<&DockWidgetConfig> = widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Left))
        .collect();
    let center_widgets: Vec<&DockWidgetConfig> = widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Center))
        .collect();
    let right_widgets: Vec<&DockWidgetConfig> = widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Right))
        .collect();

    if is_vertical {
        let mut cur = cap_y + 10.0;
        if !left_widgets.is_empty() {
            for (idx, w) in left_widgets.iter().enumerate() {
                if idx > 0 {
                    cur += 4.0;
                    draw_hairline_h(ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
                    cur += 5.0;
                }
                let h = vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl);
                draw_widget_v(
                    ctx,
                    dwrite,
                    d2d_factory,
                    w,
                    [cap_x + 4.0, cur, cap_w - 8.0, h],
                    cap_x,
                    cap_w,
                    cfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    weather,
                    battery,
                    system_battery,
                    connectivity,
                    battery_pulse,
                    audio,
                    now_str,
                    alarm_lbl,
                    alarm_active,
                    cursor_dip,
                    dt,
                    hits,
                    icon_cache,
                    hover_weights,
                    any_animating,
                );
                cur += h;
            }
            cur += 7.0;
            draw_hairline_h(ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
            cur += 9.0;
        }

        let mut bottom = cap_y + cap_h - 10.0;
        if !right_widgets.is_empty() {
            for (idx, w) in right_widgets.iter().rev().enumerate() {
                if idx > 0 {
                    bottom -= 5.0;
                    draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
                    bottom -= 5.0;
                }
                let h = vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl);
                bottom -= h;
                draw_widget_v(
                    ctx,
                    dwrite,
                    d2d_factory,
                    w,
                    [cap_x + 4.0, bottom, cap_w - 8.0, h],
                    cap_x,
                    cap_w,
                    cfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    weather,
                    battery,
                    system_battery,
                    connectivity,
                    battery_pulse,
                    audio,
                    now_str,
                    alarm_lbl,
                    alarm_active,
                    cursor_dip,
                    dt,
                    hits,
                    icon_cache,
                    hover_weights,
                    any_animating,
                );
            }
            bottom -= 7.0;
            draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
            bottom -= 6.0;
        }

        let mut center_reserve = 0.0;
        for w in &center_widgets {
            center_reserve += vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl) + 10.0;
        }
        let apps_end = draw_apps_strip(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            cur,
            (bottom - center_reserve).max(cur),
            true,
            mcfg,
            tokens,
            accent,
            pinned,
            all_running,
            unpinned_running,
            cursor_dip,
            max_mag,
            dt,
            drag_state,
            last_pinned_slots,
            hits,
            icon_cache,
            hover_weights,
            any_animating,
        );
        let mut cy = apps_end + 4.0;
        for w in center_widgets {
            let h = vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl);
            if cy + h > bottom {
                break;
            }
            draw_widget_v(
                ctx,
                dwrite,
                d2d_factory,
                w,
                [cap_x + 4.0, cy, cap_w - 8.0, h],
                cap_x,
                cap_w,
                cfg,
                tokens,
                accent,
                hw,
                media,
                weather,
                battery,
                system_battery,
                connectivity,
                battery_pulse,
                audio,
                now_str,
                alarm_lbl,
                alarm_active,
                cursor_dip,
                dt,
                hits,
                icon_cache,
                hover_weights,
                any_animating,
            );
            cy += h + 10.0;
        }
        return;
    }

    // === HORIZONTAL HALOBAR-INSPIRED DOCK ===
    let mut cur = cap_x + 12.0;
    let center_y = cap_y + cap_h * 0.5;
    let batt_budget = 260.0_f32.min((cap_w * 0.28).max(74.0));
    let (_, batt_mode) = resolve_battery_dock_layout(cfg, battery, batt_budget);

    let clock_is_wide = now_str.0.len() > 5;
    if !left_widgets.is_empty() {
        for (idx, w) in left_widgets.iter().enumerate() {
            if idx > 0 {
                cur += 7.0;
                draw_hairline_v(ctx, cur, center_y - 11.0, 22.0, div_col);
                cur += 7.0;
            }
            let ww = horizontal_widget_width_dip(
                w,
                cfg,
                clock_is_wide,
                media,
                lyric,
                weather,
                battery,
                system_battery,
                alarm_lbl,
                batt_budget,
            );
            let h = if w.kind == DockWidgetKind::Launcher { 34.0 } else { 30.0 };
            draw_widget_h(
                ctx,
                dwrite,
                d2d_factory,
                w,
                [cur, center_y - h * 0.5, ww, h],
                center_y,
                cfg,
                tokens,
                accent,
                hw,
                media,
                album_bmp,
                lyric,
                weather,
                battery,
                system_battery,
                connectivity,
                batt_mode,
                battery_pulse,
                audio,
                now_str,
                alarm_lbl,
                alarm_active,
                cursor_dip,
                dt,
                hits,
                icon_cache,
                hover_weights,
                any_animating,
            );
            cur += ww;
        }
        cur += 8.0;
        draw_hairline_v(ctx, cur, center_y - 11.0, 22.0, div_col);
        cur += 9.0;
    }

    let total_apps = pinned.len()
        + if mcfg.show_running_apps {
            unpinned_running.len()
        } else {
            0
        };
    let min_apps_reserve = (total_apps.min(8) as f32) * 32.0;
    let full_right_w: f32 = right_widgets
        .iter()
        .enumerate()
        .map(|(i, w)| {
            horizontal_widget_width_dip(
                w,
                cfg,
                clock_is_wide,
                media,
                lyric,
                weather,
                battery,
                system_battery,
                alarm_lbl,
                batt_budget,
            ) + if i > 0 { 14.0 } else { 0.0 }
        })
        .sum();
    let compact_media = media.active
        && !media.title.is_empty()
        && right_widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::MediaLyrics)
        && ((cap_x + cap_w - 12.0 - full_right_w - 17.0) - cur) < min_apps_reserve;

    let mut right = cap_x + cap_w - 12.0;
    let mut has_right = false;
    for w in right_widgets.iter().rev() {
        let mut cur_batt_mode = batt_mode;
        let ww = if compact_media && w.kind == DockWidgetKind::MediaLyrics {
            76.0
        } else {
            horizontal_widget_width_dip(
                w,
                cfg,
                clock_is_wide,
                media,
                lyric,
                weather,
                battery,
                system_battery,
                alarm_lbl,
                batt_budget,
            )
        };
        let sep_cost = if has_right { 14.0 } else { 0.0 };
        let ww = if w.kind == DockWidgetKind::Battery && right - cur < ww + sep_cost + 24.0 {
            let avail = (right - cur - sep_cost - 24.0).max(0.0);
            let (cw, cm) = resolve_battery_dock_layout(cfg, battery, avail);
            cur_batt_mode = cm;
            cw
        } else {
            ww
        };
        if right - cur < ww + sep_cost + 24.0 {
            continue;
        }
        if has_right {
            right -= 7.0;
            draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
            right -= 7.0;
        }
        right -= ww;
        let h = match w.kind {
            DockWidgetKind::TraySettings | DockWidgetKind::Power | DockWidgetKind::Clock => 32.0,
            DockWidgetKind::AlarmsTimers if alarm_lbl.is_some() => 25.0,
            _ => 30.0,
        };
        draw_widget_h(
            ctx,
            dwrite,
            d2d_factory,
            w,
            [right, center_y - h * 0.5, ww, h],
            center_y,
            cfg,
            tokens,
            accent,
            hw,
            media,
            album_bmp,
            lyric,
            weather,
            battery,
            system_battery,
            connectivity,
            cur_batt_mode,
            battery_pulse,
            audio,
            now_str,
            alarm_lbl,
            alarm_active,
            cursor_dip,
            dt,
            hits,
            icon_cache,
            hover_weights,
            any_animating,
        );
        has_right = true;
    }

    let apps_limit = if has_right {
        right -= 8.5;
        draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
        right - 8.5
    } else {
        cap_x + cap_w - 10.0
    };

    let mut center_reserve = 0.0;
    for w in &center_widgets {
        center_reserve += horizontal_widget_width_dip(
            w,
            cfg,
            clock_is_wide,
            media,
            lyric,
            weather,
            battery,
            system_battery,
            alarm_lbl,
            batt_budget,
        ) + 14.0;
    }

    let apps_end = draw_apps_strip(
        ctx,
        d2d_factory,
        position,
        cap_bounds,
        cur,
        (apps_limit - center_reserve).max(cur),
        false,
        mcfg,
        tokens,
        accent,
        pinned,
        all_running,
        unpinned_running,
        cursor_dip,
        max_mag,
        dt,
        drag_state,
        last_pinned_slots,
        hits,
        icon_cache,
        hover_weights,
        any_animating,
    );

    let mut cx = apps_end + 4.0;
    for w in center_widgets {
        let ww = horizontal_widget_width_dip(
            w,
            cfg,
            clock_is_wide,
            media,
            lyric,
            weather,
            battery,
            system_battery,
            alarm_lbl,
            batt_budget,
        );
        if cx + ww > apps_limit {
            break;
        }
        draw_hairline_v(ctx, cx, center_y - 11.0, 22.0, div_col);
        cx += 7.0;
        draw_widget_h(
            ctx,
            dwrite,
            d2d_factory,
            w,
            [cx, center_y - 15.0, ww, 30.0],
            center_y,
            cfg,
            tokens,
            accent,
            hw,
            media,
            album_bmp,
            lyric,
            weather,
            battery,
            system_battery,
            connectivity,
            batt_mode,
            battery_pulse,
            audio,
            now_str,
            alarm_lbl,
            alarm_active,
            cursor_dip,
            dt,
            hits,
            icon_cache,
            hover_weights,
            any_animating,
        );
        cx += ww + 7.0;
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn current_clock_strings(use_24h: bool, show_seconds: bool) -> (String, String) {
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        let time = if use_24h {
            if show_seconds {
                format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
            } else {
                format!("{:02}:{:02}", st.wHour, st.wMinute)
            }
        } else {
            let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
            let h12 = match st.wHour % 12 {
                0 => 12,
                h => h,
            };
            format!("{:02}:{:02} {}", h12, st.wMinute, ampm)
        };
        let month_name = match st.wMonth {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            _ => "Dec",
        };
        let date = format!("{:02} {}", st.wDay, month_name);
        (time, date)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitor() -> MonitorInfo {
        MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            work_x: 0,
            work_y: 0,
            work_width: 2560,
            work_height: 1440,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 180,
            is_portrait: false,
            hmonitor_raw: 0,
        }
    }

    #[test]
    fn desired_work_area_expands_to_full_monitor_in_auto_hide_and_reserves_when_docked() {
        let mon = sample_monitor();
        let mut cfg = MiniGlassConfig::default();
        assert!(cfg.taskbar.hide_native);
        assert!(cfg.dock.enabled);
        assert!(cfg.dock.default_monitor.enabled);

        cfg.dock.default_monitor.visibility = DockVisibilityMode::AutoHide;
        let auto_rect = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("AutoHide with hide_native=true sets full work area");
        assert_eq!(
            rect_to_arr(auto_rect),
            [mon.x, mon.y, mon.x + mon.width, mon.y + mon.height]
        );

        cfg.dock.default_monitor.visibility = DockVisibilityMode::AlwaysOnTop;
        let float_rect = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("AlwaysOnTop with hide_native=true sets full work area");
        assert_eq!(
            rect_to_arr(float_rect),
            [mon.x, mon.y, mon.x + mon.width, mon.y + mon.height]
        );

        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;
        let res_rect = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("ReserveWorkArea reserves dock strip");
        assert!(res_rect.bottom < mon.y + mon.height);
        assert_eq!(res_rect.top, mon.y);

        cfg.taskbar.hide_native = false;
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AutoHide;
        assert!(compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor).is_none());
    }

    #[test]
    fn collect_work_area_updates_detects_drift_after_cooldown_and_on_change() {
        let mut mon = sample_monitor();
        // Simulated live OS work area covering the full screen (e.g. Explorer reset rcWork)
        mon.work_width = mon.width;
        mon.work_height = mon.height;

        let mut cfg = MiniGlassConfig::default();
        cfg.dock.enabled = true;
        cfg.dock.default_monitor.enabled = true;
        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;

        let device = RenderDevice::new().expect("d3d device");
        let mut dock = DockController::new(device);

        let t0 = Instant::now();
        let (res1, fb1, changed1) = dock.collect_work_area_updates(&cfg, &[mon.clone()], t0);
        assert!(dock.any_work_reserved);
        assert!(changed1);
        assert!(fb1.is_empty());
        assert_eq!(res1.len(), 1);
        assert!(res1[0].work_rect.bottom < mon.y + mon.height);

        // Immediately checking within cooldown suppresses duplicate re-application
        let (_, _, changed2) =
            dock.collect_work_area_updates(&cfg, &[mon.clone()], t0 + Duration::from_millis(200));
        assert!(!changed2);

        // After cooldown, drift is detected and re-queued
        let (res3, _, changed3) =
            dock.collect_work_area_updates(&cfg, &[mon.clone()], t0 + Duration::from_millis(1300));
        assert!(changed3);
        assert_eq!(res3.len(), 1);

        // Explicit change in desired work area (e.g., dock position) applies immediately
        cfg.dock.default_monitor.position = DockPosition::Top;
        let (res4, _, changed4) =
            dock.collect_work_area_updates(&cfg, &[mon], t0 + Duration::from_millis(1350));
        assert!(changed4);
        assert_eq!(res4.len(), 1);
        assert!(res4[0].work_rect.top > 0);
        dock.any_work_reserved = false;
    }

    #[test]
    fn auto_hide_reveals_at_edges_and_inside_dock_and_hides_in_fullscreen() {
        let mon = sample_monitor();
        let mut cfg = DockMonitorConfig {
            visibility: DockVisibilityMode::AutoHide,
            ..Default::default()
        };
        let base_rect = compute_dock_rect(&mon, &cfg, 760.0, 66.0, 0.0);

        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 720]),
            false,
            true
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([base_rect.x + 100, base_rect.y + 10]),
            false,
            true
        ));
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 1435]),
            false,
            true
        ));
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([base_rect.x + 100, base_rect.y + 10]),
            false,
            false
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 1435]),
            true,
            false
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([-100, 1435]),
            false,
            false
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            None,
            false,
            false
        ));

        cfg.position = DockPosition::Left;
        let left_rect = compute_dock_rect(&mon, &cfg, 500.0, 66.0, 0.0);
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            left_rect,
            Some([4, 700]),
            false,
            true
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            left_rect,
            Some([400, 700]),
            false,
            false
        ));
    }

    #[test]
    fn auto_hide_poll_and_hover_converge_without_infinite_redraw() {
        let dev = RenderDevice::new().expect("render device");
        let mon = sample_monitor();
        let mut cfg = MiniGlassConfig::default();
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AutoHide;
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let hw = HardwareSnapshot::default();
        let media = MediaSnapshot::default();

        let mut dock = DockController::new(dev);
        dock.sync_monitors(&cfg, std::slice::from_ref(&mon))
            .expect("sync auto-hide dock");

        let no_fs = FullscreenReport::default();
        let _ = dock
            .update_and_render(
                &cfg,
                &tokens,
                [0.4, 0.7, 1.0, 1.0],
                &hw,
                &media,
                &BatterySnapshot::default(),
                &ConnectivitySnapshot::default(),
                0.016,
                0.1,
                Some([1280, 720]),
                &no_fs,
            )
            .expect("render");
        assert!(dock.instances[0].hide_spring.target > 0.5);

        let base_rect = compute_dock_rect(
            &mon,
            &surface_cfg(&cfg.dock.config_for_monitor(&mon.id)),
            dock.instances[0].last_length_dip,
            surface_thick_dip(false),
            0.0,
        );
        assert!(!dock.poll_cursor_state_changed(
            &cfg,
            Some([base_rect.x + 80, base_rect.y + 10]),
            &no_fs
        ));

        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 1435]), &no_fs));
        let _ = dock
            .update_and_render(
                &cfg,
                &tokens,
                [0.4, 0.7, 1.0, 1.0],
                &hw,
                &media,
                &BatterySnapshot::default(),
                &ConnectivitySnapshot::default(),
                0.016,
                0.2,
                Some([1280, 1435]),
                &no_fs,
            )
            .expect("reveal");
        assert!(dock.instances[0].hide_spring.target < 0.5);

        let hwnd_raw = dock.instances[0].surface.hwnd.0 as isize;
        let _ = dock.handle_mouse_input(hwnd_raw, WM_MOUSEMOVE, 120, 30, 0);
        assert!(dock.has_active_hover());

        assert!(dock.poll_cursor_state_changed(&cfg, Some([10, 1435]), &no_fs));
        let _ = dock
            .update_and_render(
                &cfg,
                &tokens,
                [0.4, 0.7, 1.0, 1.0],
                &hw,
                &media,
                &BatterySnapshot::default(),
                &ConnectivitySnapshot::default(),
                0.016,
                0.3,
                Some([10, 1435]),
                &no_fs,
            )
            .expect("clear hover at edge");
        assert!(!dock.has_active_hover());
        assert!(!dock.poll_cursor_state_changed(&cfg, Some([10, 1435]), &no_fs));

        cfg.dock.default_monitor.visibility = DockVisibilityMode::AlwaysOnTop;
        dock.sync_monitors(&cfg, std::slice::from_ref(&mon))
            .expect("sync always-on-top");
        let fs_this_mon = FullscreenReport {
            state: miniglass_core::FullscreenState::D3dFullscreen,
            monitor_hmon: None,
        };
        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 720]), &fs_this_mon));
        let _ = dock
            .update_and_render(
                &cfg,
                &tokens,
                [0.4, 0.7, 1.0, 1.0],
                &hw,
                &media,
                &BatterySnapshot::default(),
                &ConnectivitySnapshot::default(),
                0.016,
                0.4,
                Some([1280, 720]),
                &fs_this_mon,
            )
            .expect("hide in fullscreen");
        assert!(dock.instances[0].hide_spring.target > 0.5);
        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 720]), &no_fs));
    }

    #[test]
    fn multi_monitor_fullscreen_only_hides_active_monitor_dock() {
        let dev = RenderDevice::new().expect("render device");
        let mut mon1 = sample_monitor();
        mon1.id = "DISPLAY1".into();
        mon1.hmonitor_raw = 111;
        let mut mon2 = sample_monitor();
        mon2.id = "DISPLAY2".into();
        mon2.is_primary = false;
        mon2.x = 2560;
        mon2.work_x = 2560;
        mon2.hmonitor_raw = 222;

        let mut cfg = MiniGlassConfig::default();
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AlwaysOnTop;
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let hw = HardwareSnapshot::default();
        let media = MediaSnapshot::default();

        let mut dock = DockController::new(dev);
        dock.sync_monitors(&cfg, &[mon1, mon2])
            .expect("sync dual monitor docks");

        let fs_mon1 = FullscreenReport {
            state: miniglass_core::FullscreenState::BorderlessFullscreenWindow,
            monitor_hmon: Some(111),
        };
        let _ = dock
            .update_and_render(
                &cfg,
                &tokens,
                [0.4, 0.7, 1.0, 1.0],
                &hw,
                &media,
                &BatterySnapshot::default(),
                &ConnectivitySnapshot::default(),
                0.016,
                0.1,
                None,
                &fs_mon1,
            )
            .expect("render dual monitor");
        assert!(dock.instances[0].hide_spring.target > 0.5);
        assert!(dock.instances[1].hide_spring.target < 0.5);
    }

    #[test]
    fn pinned_app_drag_reorders_and_apply_dock_event_mutates_config() {
        let dev = RenderDevice::new().expect("render device");
        let mon = sample_monitor();
        let mut cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let hw = HardwareSnapshot::default();
        let media = MediaSnapshot::default();

        let mut dock = DockController::new(dev);
        dock.sync_monitors(&cfg, std::slice::from_ref(&mon))
            .expect("sync dock");
        let no_fs = FullscreenReport::default();
        let _ = dock
            .update_and_render(
                &cfg,
                &tokens,
                [0.4, 0.7, 1.0, 1.0],
                &hw,
                &media,
                &BatterySnapshot::default(),
                &ConnectivitySnapshot::default(),
                0.016,
                0.1,
                None,
                &no_fs,
            )
            .expect("initial render");

        let hwnd_raw = dock.instances[0].surface.hwnd.0 as isize;
        let slots = dock.instances[0].last_pinned_slots.clone();
        assert!(slots.len() >= 3);
        let s0 = slots[0];
        let s2 = slots[2];

        let _ = dock.handle_mouse_input(
            hwnd_raw,
            WM_LBUTTONDOWN,
            (s0[0] + s0[2] * 0.5) as i32,
            (s0[1] + s0[3] * 0.5) as i32,
            0,
        );
        let _ = dock.handle_mouse_input(
            hwnd_raw,
            WM_MOUSEMOVE,
            (s2[0] + s2[2] * 0.5) as i32,
            (s2[1] + s2[3] * 0.5) as i32,
            0,
        );
        let events = dock.handle_mouse_input(
            hwnd_raw,
            WM_LBUTTONUP,
            (s2[0] + s2[2] * 0.5) as i32,
            (s2[1] + s2[3] * 0.5) as i32,
            0,
        );
        assert!(matches!(
            events.first(),
            Some(DockEvent::ReorderPinnedApp {
                from_index: 0,
                to_index: 2
            })
        ));
        assert!(apply_dock_event(&mut cfg, &events[0]));
        assert_eq!(cfg.dock.pinned_apps[2].id, "explorer");

        // Test MovePinnedAppLeft, widget zone/order, custom button, and visibility events
        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::MovePinnedAppLeft { index: 2 }
        ));
        assert_eq!(cfg.dock.pinned_apps[1].id, "explorer");

        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::SetDockWidgetZone {
                monitor_id: "DISPLAY1".into(),
                widget_id: "weather".into(),
                zone: DockZone::Center,
            }
        ));
        let eff = cfg
            .dock
            .config_for_monitor("DISPLAY1")
            .effective_widgets(&cfg.dock.custom_buttons);
        assert_eq!(
            eff.iter()
                .find(|w| w.id == "weather")
                .map(|w| w.zone),
            Some(DockZone::Center)
        );
        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::HideDockWidget {
                monitor_id: "DISPLAY1".into(),
                widget_id: "weather".into(),
                kind: DockWidgetKind::Weather,
            }
        ));
        assert!(!cfg.dock.default_monitor.show_weather);

        // Battery DockEvent mutations
        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::ToggleBatteryDeviceMute {
                device_id: "m1".into()
            }
        ));
        assert!(cfg.battery.is_device_muted("m1"));
        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::ToggleBatteryDeviceHidden {
                device_id: "m1".into()
            }
        ));
        assert!(cfg.battery.is_device_hidden("m1"));
        assert!(apply_dock_event(&mut cfg, &DockEvent::UnhideAllBatteryDevices));
        assert!(!cfg.battery.is_device_hidden("m1"));
    }

    #[test]
    fn desktop_auto_hide_pinning_respects_mode_windows_and_fullscreen() {
        let mut mcfg = DockMonitorConfig {
            visibility: DockVisibilityMode::AutoHide,
            auto_hide_show_on_desktop: true,
            ..Default::default()
        };
        assert!(is_desktop_auto_hide_pinned(&mcfg, false, false));
        assert!(!is_desktop_auto_hide_pinned(&mcfg, false, true));
        assert!(!is_desktop_auto_hide_pinned(&mcfg, true, false));

        mcfg.auto_hide_show_on_desktop = false;
        assert!(!is_desktop_auto_hide_pinned(&mcfg, false, false));

        mcfg.auto_hide_show_on_desktop = true;
        mcfg.visibility = DockVisibilityMode::ReserveWorkArea;
        assert!(!is_desktop_auto_hide_pinned(&mcfg, false, false));
    }

    #[test]
    fn dock_overlap_dodge_ignores_small_centered_window_and_dodges_overlapping_windows() {
        let mon = MonitorInfo {
            id: "mon-1".into(),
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
            refresh_hz: 180,
            is_portrait: false,
            hmonitor_raw: 1,
        };

        // Bottom dock: centered 860px wide
        let mcfg = DockMonitorConfig {
            position: DockPosition::Bottom,
            visibility: DockVisibilityMode::AutoHide,
            auto_hide_show_on_desktop: true,
            edge_margin: 12,
            ..Default::default()
        };
        let scfg = surface_cfg(&mcfg);
        let base_bottom =
            compute_dock_rect(&mon, &scfg, 860.0 + SHADOW_PAD_DIP * 2.0, surface_thick_dip(false), 0.0);
        let zone_bottom = dock_overlap_zone_px(&mon, &mcfg, base_bottom);
        assert_eq!(zone_bottom[3], 1080); // extends down to bottom monitor edge

        // Small centered installer dialog does NOT touch dock zone
        let small_centered = [720, 440, 1200, 620];
        assert!(!rects_intersect(zone_bottom, small_centered));

        // Window beside dock (left corner above bottom margin) does NOT overlap dock
        let side_window = [40, 820, 480, 1060];
        assert!(!rects_intersect(zone_bottom, side_window));

        // Window overlapping dock capsule or maximized window DOES intersect
        let overlapping = [600, 700, 1200, 1030];
        assert!(rects_intersect(zone_bottom, overlapping));
        let edge_strip_overlap = [800, 1072, 1100, 1080];
        assert!(rects_intersect(zone_bottom, edge_strip_overlap));

        // Top, Left, and Right edge extensions
        let mut top_cfg = mcfg.clone();
        top_cfg.position = DockPosition::Top;
        let top_base =
            compute_dock_rect(&mon, &surface_cfg(&top_cfg), 600.0, surface_thick_dip(false), 0.0);
        assert_eq!(dock_overlap_zone_px(&mon, &top_cfg, top_base)[1], 0);

        let mut left_cfg = mcfg.clone();
        left_cfg.position = DockPosition::Left;
        let left_base =
            compute_dock_rect(&mon, &surface_cfg(&left_cfg), 600.0, surface_thick_dip(true), 0.0);
        assert_eq!(dock_overlap_zone_px(&mon, &left_cfg, left_base)[0], 0);

        let mut right_cfg = mcfg;
        right_cfg.position = DockPosition::Right;
        let right_base =
            compute_dock_rect(&mon, &surface_cfg(&right_cfg), 600.0, surface_thick_dip(true), 0.0);
        assert_eq!(dock_overlap_zone_px(&mon, &right_cfg, right_base)[2], 1920);
    }

    #[test]
    fn narrow_dock_compacts_apps_strip_without_leaving_gap() {
        // Plenty of room keeps full 42 dip spacing
        assert_eq!(compute_apps_strip_layout(400.0, 8, false), (8, 42.0, 1.0));

        // 9 apps in 370 dip compacts slightly so all 9 fit and fill the full width
        let (vis9, step9, scale9) = compute_apps_strip_layout(370.0, 9, false);
        assert_eq!(vis9, 9);
        assert!((step9 * vis9 as f32 - 370.0).abs() < 0.5);
        assert!(scale9 < 1.0 && scale9 > 0.9);

        // 12 apps in 370 dip compacts cleanly
        let (vis12, step12, scale12) = compute_apps_strip_layout(370.0, 12, false);
        assert_eq!(vis12, 12);
        assert!((step12 * vis12 as f32 - 370.0).abs() < 0.5);
        assert!((0.72..0.8).contains(&scale12));

        // 16 apps in 370 dip caps at 12 and fills 370 dip without a trailing gap
        let (vis16, step16, _) = compute_apps_strip_layout(370.0, 16, false);
        assert_eq!(vis16, 12);
        assert!((step16 * vis16 as f32 - 370.0).abs() < 0.5);
    }

    #[test]
    fn system_battery_dock_widget_hides_without_battery_and_shows_on_laptop() {
        let cfg = MiniGlassConfig::default();
        let w = DockWidgetConfig {
            id: "system_battery".into(),
            kind: DockWidgetKind::SystemBattery,
            zone: DockZone::Right,
            visible: true,
            ..Default::default()
        };
        let desktop_batt = SystemBatteryStatus {
            has_battery: false,
            ..Default::default()
        };
        let laptop_batt = SystemBatteryStatus {
            has_battery: true,
            percent: 84,
            ..Default::default()
        };
        assert_eq!(
            horizontal_widget_width_dip(
                &w,
                &cfg,
                false,
                &MediaSnapshot::default(),
                None,
                &WeatherSnapshot::default(),
                &BatterySnapshot::default(),
                &desktop_batt,
                None,
                200.0,
            ),
            0.0
        );
        assert_eq!(
            vertical_widget_height_dip(&w, &cfg, &BatterySnapshot::default(), &desktop_batt, None),
            0.0
        );
        assert!(
            horizontal_widget_width_dip(
                &w,
                &cfg,
                false,
                &MediaSnapshot::default(),
                None,
                &WeatherSnapshot::default(),
                &BatterySnapshot::default(),
                &laptop_batt,
                None,
                200.0,
            ) > 40.0
        );
        assert!(
            vertical_widget_height_dip(&w, &cfg, &BatterySnapshot::default(), &laptop_batt, None)
                > 25.0
        );
    }
}
