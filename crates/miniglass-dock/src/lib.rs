pub mod context_menu;
mod events;
pub mod layout;
mod render_dock_widgets;
mod render_strip;
pub mod stacks_flyout;
pub mod timers_flyout;
pub mod tray_flyout;
pub mod widget_popups;
pub mod widgets_render;
pub mod window_preview;
pub mod windows_enum;

pub use events::{apply_dock_event, pin_dropped_app_event, DockEvent};
pub use window_preview::{
    compute_preview_layout, fit_thumbnail_rect_px, point_in_hover_bridge, PreviewCardLayout,
    PreviewPopupLayout, WindowPreviewPopup,
};
pub use windows_enum::{
    extract_title_progress, focus_window_restore, is_uac_prompt_window,
    trigger_windows_notification_center,
};

use anyhow::Result;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, DragQueryPoint, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, WM_CAPTURECHANGED, WM_DROPFILES, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONUP,
};

use miniglass_core::i18n::Language;
use miniglass_core::{
    adjust_master_volume, appbar_edge_for_position, current_work_area_for_monitor,
    get_master_volume, open_native_notification_center, query_system_battery_status,
    query_virtual_desktops, remove_all_reserved_appbars, restore_all_work_areas, send_media_action,
    set_power_performance_mode, switch_virtual_desktop, sync_reserved_appbars_async,
    AppBarReservation, AudioStatus, BatterySnapshot, ConnectivitySnapshot, DockConfig,
    DockMonitorConfig, DockPosition, DockStackConfig, DockVisibilityMode, DockWidgetConfig,
    DockWidgetKind, FocusDurations, FocusModeState, FullscreenReport, HardwareSnapshot,
    LyricsService, LyricsState, MediaAction, MediaSnapshot, MiniGlassConfig, MonitorInfo,
    NotificationsSnapshot, SystemBatteryStatus, ThemeId, ThemeTokens, VirtualDesktopSnapshot,
    WeatherService, WeatherSnapshot,
};
#[cfg(test)]
use miniglass_core::DockZone;
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, create_bitmap_from_rgba, CompositionSurface, GlassMenuTheme,
    GlassUniforms, RenderDevice, SharedBackdrop, SpringValue, WindowPlacement,
};

use crate::context_menu::{
    show_dock_app_menu, show_dock_widget_menu, show_general_dock_menu, AppMenuTarget,
    DockContextChoice,
};
use crate::events::{push_context_choice_event, DockHitZone, HitAction, PinnedDragState};
use crate::layout::{
    compute_dock_rect, compute_dock_reserve_px, compute_reserved_work_area, DockRect,
};
use crate::render_dock_widgets::{
    compute_dock_length_dip, current_clock_strings, draw_dock_d2d, DockExtraState,
};
#[cfg(test)]
use crate::render_dock_widgets::{horizontal_widget_width_dip, vertical_widget_height_dip};
#[cfg(test)]
use crate::render_strip::compute_apps_strip_layout;
use crate::stacks_flyout::DockStacksFlyout;
use crate::timers_flyout::{DockTimerState, TimerInputOutcome};
use crate::tray_flyout::DockTrayFlyout;
use crate::widget_popups::{DockWidgetPopup, PopupOutcome, PopupRenderContext, WidgetPopupKind};
use crate::window_preview::{PreviewHoverTarget, PreviewMouseOutcome, PreviewWindowEntry};
use crate::windows_enum::{
    activate_or_toggle_window, app_matches_window, close_window, enumerate_open_window_states,
    enumerate_running_windows, launch_app, launch_app_with_files, open_files_with_shell,
    resolve_dropped_app_to_pinned, windows_for_pinned_app, windows_for_running_window,
    OpenWindowRect, RunningWindow,
};

pub(crate) const SHADOW_PAD_DIP: f32 = 10.0;
const CAPSULE_THICK_DIP_H: f32 = 52.0;
const CAPSULE_THICK_DIP_V: f32 = 54.0;
const COMPACT_BAR_THICK_DIP_H: f32 = 44.0;
const COMPACT_BAR_THICK_DIP_V: f32 = 46.0;
const AUTO_HIDE_LEAVE_DELAY_MS: u64 = 260;
const DRAG_THRESHOLD_DIP: f32 = 6.0;

fn capsule_thick_dip(is_vertical: bool) -> f32 {
    if is_vertical {
        CAPSULE_THICK_DIP_V
    } else {
        CAPSULE_THICK_DIP_H
    }
}

fn compact_capsule_thick_dip(is_vertical: bool) -> f32 {
    if is_vertical {
        COMPACT_BAR_THICK_DIP_V
    } else {
        COMPACT_BAR_THICK_DIP_H
    }
}

fn work_area_cfg_and_thick(mcfg: &DockMonitorConfig, is_vertical: bool) -> (DockMonitorConfig, f32) {
    if mcfg.adaptive_compact_bar && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea) {
        let mut compact_cfg = mcfg.clone();
        compact_cfg.edge_margin = 0;
        (compact_cfg, compact_capsule_thick_dip(is_vertical))
    } else {
        (mcfg.clone(), capsule_thick_dip(is_vertical))
    }
}

fn compute_compact_bar_rect(
    monitor: &MonitorInfo,
    mcfg: &DockMonitorConfig,
    hide_progress: f32,
) -> DockRect {
    let scale = mcfg.scale.clamp(0.65, 1.8) * monitor.scale_factor;
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    let thick_px = (compact_capsule_thick_dip(is_vertical) * scale).round() as i32;
    let slide_px = ((thick_px + 8) as f32 * hide_progress.clamp(0.0, 1.0)).round() as i32;

    match mcfg.position {
        DockPosition::Bottom => DockRect {
            x: monitor.x,
            y: monitor.y + monitor.height - thick_px + slide_px,
            width: monitor.width,
            height: thick_px,
        },
        DockPosition::Top => DockRect {
            x: monitor.x,
            y: monitor.y - slide_px,
            width: monitor.width,
            height: thick_px,
        },
        DockPosition::Left => DockRect {
            x: monitor.x - slide_px,
            y: monitor.y,
            width: thick_px,
            height: monitor.height,
        },
        DockPosition::Right => DockRect {
            x: monitor.x + monitor.width - thick_px + slide_px,
            y: monitor.y,
            width: thick_px,
            height: monitor.height,
        },
    }
}

fn lerp_dock_rect(a: DockRect, b: DockRect, t: f32) -> DockRect {
    let k = t.clamp(0.0, 1.0);
    let lerp = |u: i32, v: i32| -> i32 { (u as f32 + (v - u) as f32 * k).round() as i32 };
    DockRect {
        x: lerp(a.x, b.x),
        y: lerp(a.y, b.y),
        width: lerp(a.width, b.width).max(32),
        height: lerp(a.height, b.height).max(32),
    }
}

fn is_adaptive_compact_active(
    mcfg: &DockMonitorConfig,
    mon_fullscreen: bool,
    has_open_window: bool,
) -> bool {
    !mon_fullscreen
        && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
        && mcfg.adaptive_compact_bar
        && has_open_window
}

fn window_triggers_compact_bar_on_monitor(win: OpenWindowRect, mon: &MonitorInfo) -> bool {
    let [wl, wt, wr, wb] = win.rect;
    let ml = mon.x;
    let mt = mon.y;
    let mr = mon.x + mon.width;
    let mb = mon.y + mon.height;
    let iw = (wr.min(mr) - wl.max(ml)).max(0);
    let ih = (wb.min(mb) - wt.max(mt)).max(0);
    if iw == 0 || ih == 0 {
        return false;
    }

    let cx = wl + (wr - wl) / 2;
    let cy = wt + (wb - wt) / 2;
    let center_in_mon = mon.contains_point(cx, cy);
    let covers_majority =
        (iw as i64) * 2 >= mon.width as i64 && (ih as i64) * 2 >= mon.height as i64;
    if !center_in_mon && !covers_majority {
        return false;
    }

    win.is_maximized
        || ((iw as i64) * 100 >= (mon.width as i64) * 92
            && (ih as i64) * 100 >= (mon.height as i64) * 85)
}

fn surface_thick_dip(is_vertical: bool) -> f32 {
    capsule_thick_dip(is_vertical) + SHADOW_PAD_DIP * 2.0
}

fn surface_cfg(mcfg: &DockMonitorConfig) -> DockMonitorConfig {
    let mut c = mcfg.clone();
    c.edge_margin = (mcfg.edge_margin - SHADOW_PAD_DIP as i32).max(0);
    c
}

pub(crate) fn step_hover(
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

pub(crate) fn step_smooth_val(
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

pub(crate) fn pt_in_rect(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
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
    compact_morph_spring: SpringValue,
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
    last_apps_strip_rect: [f32; 4],
    drop_files_enabled: bool,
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
        let (wa_cfg, wa_thick) = work_area_cfg_and_thick(mcfg, is_vertical);
        Some(compute_reserved_work_area(monitor, &wa_cfg, wa_thick))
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
    let pad = (SHADOW_PAD_DIP * monitor.scale_factor.max(0.5)).round() as i32;
    let span_left = base_rect.x + pad;
    let span_right = (base_rect.x + base_rect.width - pad).max(span_left + 1);
    let span_top = base_rect.y + pad;
    let span_bottom = (base_rect.y + base_rect.height - pad).max(span_top + 1);

    let near_edge = cursor_screen.is_some_and(|[cx, cy]| {
        if !monitor.contains_point(cx, cy) {
            return false;
        }
        let thresh = (4.0 * monitor.scale_factor.max(1.0)).round().max(3.0) as i32;
        match mcfg.position {
            DockPosition::Bottom => {
                cy >= monitor.y + monitor.height - thresh && cx >= span_left && cx < span_right
            }
            DockPosition::Top => {
                cy <= monitor.y + thresh && cx >= span_left && cx < span_right
            }
            DockPosition::Left => {
                cx <= monitor.x + thresh && cy >= span_top && cy < span_bottom
            }
            DockPosition::Right => {
                cx >= monitor.x + monitor.width - thresh && cy >= span_top && cy < span_bottom
            }
        }
    });
    let inside_revealed_dock = !currently_hidden
        && cursor_screen.is_some_and(|[cx, cy]| {
            let [ol, ot, or, ob] = dock_overlap_zone_px(monitor, mcfg, base_rect);
            point_in_dock_rect(cx, cy, base_rect)
                || (cx >= ol && cx < or && cy >= ot && cy < ob)
        });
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

struct QueuedFileDrop {
    hwnd_raw: isize,
    pt_px: [i32; 2],
    files: Vec<String>,
}

fn extract_hdrop_files_and_point(hdrop: HDROP) -> ([i32; 2], Vec<String>) {
    let mut pt = POINT::default();
    let mut files = Vec::new();
    unsafe {
        let _ = DragQueryPoint(hdrop, &mut pt);
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
        for idx in 0..count {
            let len = DragQueryFileW(hdrop, idx, None);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = DragQueryFileW(hdrop, idx, Some(&mut buf));
            if copied > 0 {
                files.push(String::from_utf16_lossy(&buf[..copied as usize]));
            }
        }
        DragFinish(hdrop);
    }
    ([pt.x, pt.y], files)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationAction {
    Dismiss(u32),
    ClearAll,
    MarkAllRead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusAction {
    TogglePause,
    Reset,
    SkipPhase,
    StartWork,
}

pub struct DockController {
    device: Arc<RenderDevice>,
    instances: Vec<DockMonitorInstance>,
    running_windows: Vec<RunningWindow>,
    flashing_hwnds: HashSet<isize>,
    pending_events: Vec<DockEvent>,
    queued_surface_drops: Arc<Mutex<Vec<QueuedFileDrop>>>,
    album_art_sig: String,
    album_art_rgba: Option<(u32, u32, Vec<u8>)>,
    monitors_with_dock_overlap: HashSet<isize>,
    monitors_with_open_windows: HashSet<isize>,
    audio: AudioStatus,
    last_work_area_applied_at: HashMap<String, (Instant, [i32; 4], u8)>,
    last_reservations: Vec<AppBarReservation>,
    any_work_reserved: bool,
    pub active_alarm_label: Option<String>,
    lyrics: LyricsService,
    weather: WeatherService,
    timers: DockTimerState,
    tray_flyout: DockTrayFlyout,
    stacks_flyout: DockStacksFlyout,
    widget_popup: DockWidgetPopup,
    window_preview: WindowPreviewPopup,
    last_weather: WeatherSnapshot,
    last_lyrics: LyricsState,
    notifications_snapshot: NotificationsSnapshot,
    pending_notification_actions: Vec<NotificationAction>,
    virtual_desktops: VirtualDesktopSnapshot,
    last_vd_poll: Instant,
    focus_state: FocusModeState,
    external_focus_managed: bool,
    pending_focus_actions: Vec<FocusAction>,
    audio_spectrum: [f32; 16],
    last_system_battery: SystemBatteryStatus,
    last_system_battery_poll: Instant,
    cached_dock_cfg: DockConfig,
    language: Language,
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
            flashing_hwnds: HashSet::new(),
            pending_events: Vec::new(),
            queued_surface_drops: Arc::new(Mutex::new(Vec::new())),
            album_art_sig: String::new(),
            album_art_rgba: None,
            monitors_with_dock_overlap: HashSet::new(),
            monitors_with_open_windows: HashSet::new(),
            audio: get_master_volume(),
            last_work_area_applied_at: HashMap::new(),
            last_reservations: Vec::new(),
            any_work_reserved: false,
            active_alarm_label: None,
            lyrics: LyricsService::new(),
            weather: WeatherService::new(),
            timers: DockTimerState::default(),
            tray_flyout: DockTrayFlyout::default(),
            stacks_flyout: DockStacksFlyout::default(),
            widget_popup: DockWidgetPopup::default(),
            window_preview: WindowPreviewPopup::default(),
            last_weather: WeatherSnapshot::default(),
            last_lyrics: LyricsState::default(),
            notifications_snapshot: NotificationsSnapshot::default(),
            pending_notification_actions: Vec::new(),
            virtual_desktops: query_virtual_desktops(),
            last_vd_poll: Instant::now(),
            focus_state: FocusModeState::default(),
            external_focus_managed: false,
            pending_focus_actions: Vec::new(),
            audio_spectrum: [0.0; 16],
            last_system_battery: query_system_battery_status(),
            last_system_battery_poll: Instant::now(),
            cached_dock_cfg: DockConfig::default(),
            language: Language::Auto,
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

    /// Snapshot of currently tracked top-level running windows (for Spotlight/Wave 3).
    pub fn running_windows_snapshot(&self) -> &[RunningWindow] {
        &self.running_windows
    }

    /// Marks or clears a window's attention/flashing badge (`HSHELL_FLASH`).
    pub fn mark_window_flashing(&mut self, hwnd_raw: isize, flashing: bool) {
        if hwnd_raw == 0 {
            return;
        }
        let changed = if flashing {
            let already_fg = self
                .running_windows
                .iter()
                .any(|w| w.hwnd_raw == hwnd_raw && w.is_foreground);
            if already_fg {
                self.flashing_hwnds.remove(&hwnd_raw)
            } else {
                self.flashing_hwnds.insert(hwnd_raw)
            }
        } else {
            self.flashing_hwnds.remove(&hwnd_raw)
        };
        if changed {
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
    }

    pub fn is_window_flashing(&self, hwnd_raw: isize) -> bool {
        self.flashing_hwnds.contains(&hwnd_raw)
    }

    fn clear_foreground_and_stale_flashing(&mut self) -> bool {
        if self.flashing_hwnds.is_empty() {
            return false;
        }
        let before = self.flashing_hwnds.len();
        self.flashing_hwnds.retain(|&hwnd| {
            self.running_windows
                .iter()
                .find(|w| w.hwnd_raw == hwnd)
                .is_some_and(|w| !w.is_foreground)
        });
        let changed = self.flashing_hwnds.len() != before;
        if changed {
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
        changed
    }

    /// Drains queued `DockEvent`s generated asynchronously (for example, dropped `.exe`/`.lnk` pins).
    pub fn take_pending_events(&mut self) -> Vec<DockEvent> {
        std::mem::take(&mut self.pending_events)
    }

    /// Updates the notification snapshot shown in the Liquid Glass Notifications flyout and
    /// reflected in the dock bell unread badge.
    pub fn set_notifications_snapshot(&mut self, snapshot: NotificationsSnapshot) {
        if self.notifications_snapshot != snapshot {
            self.notifications_snapshot = snapshot;
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
    }

    /// Drains user-triggered notification actions (dismiss, clear-all, mark-all-read).
    pub fn take_notification_actions(&mut self) -> Vec<NotificationAction> {
        std::mem::take(&mut self.pending_notification_actions)
    }

    /// Updates the virtual desktops snapshot displayed in the `VirtualDesktops` dock pill.
    pub fn set_virtual_desktops(&mut self, snapshot: VirtualDesktopSnapshot) {
        if self.virtual_desktops != snapshot {
            self.virtual_desktops = snapshot;
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
    }

    /// Synchronizes the Pomodoro focus state from the host loop into the `FocusMode` dock pill.
    pub fn set_focus_state(&mut self, state: FocusModeState) {
        self.external_focus_managed = true;
        if self.focus_state != state {
            self.focus_state = state;
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
    }

    pub fn focus_state(&self) -> &FocusModeState {
        &self.focus_state
    }

    /// Drains user-triggered focus mode actions from the dock Pomodoro pill.
    pub fn take_focus_actions(&mut self) -> Vec<FocusAction> {
        std::mem::take(&mut self.pending_focus_actions)
    }

    /// Feeds the latest 16-band WASAPI loopback audio spectrum into the dock Media pill.
    ///
    /// When all bands remain effectively unchanged (such as during silence), this is a no-op
    /// and triggers zero redraws.
    pub fn set_audio_spectrum(&mut self, bands: &[f32; 16]) {
        let mut changed = false;
        for (dst, &src) in self.audio_spectrum.iter_mut().zip(bands.iter()) {
            let clamped = src.clamp(0.0, 1.0);
            if (*dst - clamped).abs() >= 0.012 {
                *dst = clamped;
                changed = true;
            }
        }
        if changed {
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
    }

    /// Retained as a safe no-op for API compatibility.
    /// `WM_DROPFILES` is handled exclusively inside each dock surface's `WndProc` callback.
    pub fn handle_drop_files(
        &mut self,
        _hwnd_raw: isize,
        _hdrop_raw: isize,
        _cfg: &MiniGlassConfig,
    ) -> bool {
        false
    }

    fn process_file_drop(
        &mut self,
        hwnd_raw: isize,
        pt_px: [i32; 2],
        files: &[String],
        cfg: &MiniGlassConfig,
    ) -> bool {
        if !cfg.dock.enable_drag_drop || files.is_empty() {
            return false;
        }
        let Some(inst) = self
            .instances
            .iter()
            .find(|i| i.surface.hwnd.0 as isize == hwnd_raw)
        else {
            return false;
        };
        let scale = inst.monitor.scale_factor.max(0.5);
        let dip_pt = [pt_px[0] as f32 / scale, pt_px[1] as f32 / scale];

        let hit_kind = inst
            .hits
            .iter()
            .rev()
            .find(|h| pt_in_rect(Some(dip_pt), h.rect))
            .map(|h| h.kind.clone());

        match hit_kind {
            Some(HitAction::PinnedApp { exec, args, .. }) => {
                launch_app_with_files(&exec, &args, files);
                return true;
            }
            Some(HitAction::RunningWin { exe_path, .. }) => {
                if !exe_path.is_empty() {
                    launch_app_with_files(&exe_path, "", files);
                } else {
                    open_files_with_shell(files);
                }
                return true;
            }
            _ => {}
        }

        let in_apps_strip = inst.last_apps_strip_rect[2] > 0.0
            && inst.last_apps_strip_rect[3] > 0.0
            && pt_in_rect(Some(dip_pt), inst.last_apps_strip_rect);
        let on_empty_dock_bg = hit_kind.is_none();
        if in_apps_strip || on_empty_dock_bg {
            let mut pinned_any = false;
            for file in files {
                let Some(app) = resolve_dropped_app_to_pinned(Path::new(file)) else {
                    continue;
                };
                let exec_low = app.exec_path.to_ascii_lowercase();
                let args_low = app.args.to_ascii_lowercase();
                let already_cfg = cfg.dock.pinned_apps.iter().any(|p| {
                    p.exec_path.to_ascii_lowercase() == exec_low
                        && p.args.to_ascii_lowercase() == args_low
                });
                let already_pending = self.pending_events.iter().any(|ev| {
                    matches!(
                        ev,
                        DockEvent::PinRunningApp { exec_path, args, .. }
                            if exec_path.to_ascii_lowercase() == exec_low
                                && args.to_ascii_lowercase() == args_low
                    )
                });
                if !already_cfg && !already_pending {
                    self.pending_events.push(pin_dropped_app_event(app));
                    pinned_any = true;
                }
            }
            return pinned_any;
        }

        false
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.device = device;
        self.instances.clear();
        self.timers.close_immediately();
        self.tray_flyout.close_immediately();
        self.stacks_flyout.close_immediately();
        self.widget_popup.close_immediately();
        self.window_preview.close_immediately();
        self.cached_backdrops.clear();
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

    pub fn reset_work_area_backoff(&mut self) {
        self.last_work_area_applied_at.clear();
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
        const MAX_CONSECUTIVE_REAPPLIES: u8 = 3;
        const BACKOFF_COOLDOWN: Duration = Duration::from_secs(30);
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
                let (wa_cfg, thick) = work_area_cfg_and_thick(&mcfg, is_vertical);
                let reserve_px = compute_dock_reserve_px(m, &wa_cfg, thick);
                let work_rect = compute_reserved_work_area(m, &wa_cfg, thick);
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
                    let next_attempts = match self.last_work_area_applied_at.get(&m.id) {
                        Some((last_at, last_rect, attempts)) => {
                            if *last_rect != desired_arr {
                                Some(1)
                            } else {
                                let elapsed = now.saturating_duration_since(*last_at);
                                if *attempts < MAX_CONSECUTIVE_REAPPLIES {
                                    (elapsed >= REAPPLY_COOLDOWN)
                                        .then_some(attempts.saturating_add(1))
                                } else {
                                    (elapsed >= BACKOFF_COOLDOWN).then_some(*attempts)
                                }
                            }
                        }
                        None => Some(1),
                    };
                    if let Some(attempts) = next_attempts {
                        any_changed = true;
                        if !is_reserved {
                            fallback_rects.push(desired);
                        }
                        self.last_work_area_applied_at
                            .insert(m.id.clone(), (now, desired_arr, attempts));
                    }
                } else {
                    self.last_work_area_applied_at
                        .insert(m.id.clone(), (now, desired_arr, 0));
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
        if monitors.is_empty() {
            return false;
        }
        let (reservations, fallback_rects, changed) =
            self.collect_work_area_updates(cfg, monitors, Instant::now());
        if !changed {
            return false;
        }
        sync_reserved_appbars_async(reservations, fallback_rects, cfg.taskbar.hide_native);
        true
    }

    pub fn sync_monitors(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<bool> {
        if self.cached_dock_cfg != cfg.dock {
            self.cached_dock_cfg = cfg.dock.clone();
        }
        self.language = cfg.language;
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
            self.stacks_flyout.close_flyout();
            self.widget_popup.close_immediately();
            self.window_preview.close_immediately();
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
                if existing.drop_files_enabled != cfg.dock.enable_drag_drop {
                    existing.surface.enable_drop_files(cfg.dock.enable_drag_drop);
                    existing.drop_files_enabled = cfg.dock.enable_drag_drop;
                }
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
            let queued_drops = self.queued_surface_drops.clone();
            let drop_cb: miniglass_render::surface::WindowMsgCallback = Box::new(move |hwnd: HWND, msg: u32, wparam: WPARAM, _lparam: LPARAM| {
                if msg == WM_DROPFILES {
                    let hdrop_raw = wparam.0 as isize;
                    if hdrop_raw == 0 {
                        return Some(LRESULT(0));
                    }
                    let (pt_px, files) =
                        extract_hdrop_files_and_point(HDROP(hdrop_raw as *mut _));
                    if !files.is_empty() {
                        if let Ok(mut guard) = queued_drops.lock() {
                            guard.push(QueuedFileDrop {
                                hwnd_raw: hwnd.0 as isize,
                                pt_px,
                                files,
                            });
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            });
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
                Some(drop_cb),
            )?;
            surface.enable_drop_files(cfg.dock.enable_drag_drop);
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
                compact_morph_spring: SpringValue::with_params(0.0, 360.0, 34.0),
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
                last_apps_strip_rect: [0.0; 4],
                drop_files_enabled: cfg.dock.enable_drag_drop,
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
        if let Some(h) = self.stacks_flyout.hwnd() {
            out.push(h);
        }
        if let Some(h) = self.timers.hwnd() {
            out.push(h);
        }
        if let Some(h) = self.widget_popup.hwnd() {
            out.push(h);
        }
        if let Some(h) = self.window_preview.hwnd() {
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
        self.stacks_flyout.apply_shared_backdrop(backdrop);
        self.timers.apply_shared_backdrop(backdrop);
        self.widget_popup.apply_shared_backdrop(backdrop);
        self.window_preview.apply_shared_backdrop(backdrop);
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
        if let Some(mon_id) = self.stacks_flyout.active_monitor_id() {
            if let Some((_, bd)) = backdrops.iter().find(|(m, _)| m.id == mon_id) {
                self.stacks_flyout.apply_shared_backdrop(bd);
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
        if let Some(mon_id) = self.window_preview.active_monitor_id() {
            if let Some((_, bd)) = backdrops.iter().find(|(m, _)| m.id == mon_id) {
                self.window_preview.apply_shared_backdrop(bd);
            }
        }
    }

    pub fn active_popup_monitor_id(&self) -> Option<&str> {
        self.timers
            .active_monitor_id()
            .or_else(|| self.tray_flyout.active_monitor_id())
            .or_else(|| self.stacks_flyout.active_monitor_id())
            .or_else(|| self.widget_popup.active_monitor_id())
            .or_else(|| self.window_preview.active_monitor_id())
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
            || self.stacks_flyout.owns_hwnd(hwnd_raw)
            || self.widget_popup.owns_hwnd(hwnd_raw)
            || self.window_preview.owns_hwnd(hwnd_raw)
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
        self.stacks_flyout.handle_deactivate(hwnd_raw);
        self.timers.handle_deactivate(hwnd_raw);
        self.widget_popup.handle_deactivate(hwnd_raw);
    }

    pub fn close_all_popups(&mut self) {
        if self.tray_flyout.is_open_active() {
            self.tray_flyout.close_flyout();
        }
        if self.stacks_flyout.is_open_active() {
            self.stacks_flyout.close_flyout();
        }
        if self.timers.is_open_active() {
            self.timers.close_flyout();
        }
        if self.widget_popup.is_open_active() {
            self.widget_popup.close_popup();
        }
        if self.window_preview.is_visible() {
            self.window_preview.close();
        }
    }

    pub fn poll_outside_dismiss(&mut self) -> bool {
        let any_active = self.tray_flyout.is_open_active()
            || self.stacks_flyout.is_open_active()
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
            if self.stacks_flyout.take_deactivated() {
                self.stacks_flyout.close_flyout();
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
        } else if self.stacks_flyout.is_open_active() {
            self.stacks_flyout.opened_elapsed()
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
                    self.stacks_flyout.window_rect(),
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
        if self.tray_flyout.handle_key(hwnd_raw, vk)
            || self.stacks_flyout.handle_key(hwnd_raw, vk)
            || self.widget_popup.handle_key(hwnd_raw, vk)
            || self.window_preview.handle_key(hwnd_raw, vk)
        {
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
            || self.stacks_flyout.is_visible()
            || self.widget_popup.is_visible()
            || self.window_preview.is_visible()
            || self.window_preview.has_pending_hover()
            || self
                .instances
                .iter()
                .any(|inst| inst.hide_spring.target > 0.5 || inst.leave_started_at.is_some())
    }

    pub fn needs_desktop_window_poll(&self, cfg: &MiniGlassConfig) -> bool {
        cfg.dock.enabled
            && self.instances.iter().any(|inst| {
                let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
                (matches!(mcfg.visibility, DockVisibilityMode::AutoHide)
                    && mcfg.auto_hide_show_on_desktop)
                    || (matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
                        && mcfg.adaptive_compact_bar)
            })
    }

    pub fn refresh_desktop_window_presence(&mut self, cfg: &MiniGlassConfig) -> bool {
        if !self.needs_desktop_window_poll(cfg) {
            if self.monitors_with_dock_overlap.is_empty()
                && self.monitors_with_open_windows.is_empty()
            {
                return false;
            }
            self.monitors_with_dock_overlap.clear();
            self.monitors_with_open_windows.clear();
            return false;
        }
        let open_states = enumerate_open_window_states();
        let mut next_overlap = HashSet::new();
        let mut next_open_windows = HashSet::new();
        for inst in &self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            if matches!(mcfg.visibility, DockVisibilityMode::AutoHide)
                && mcfg.auto_hide_show_on_desktop
            {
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
                if open_states.iter().any(|w| rects_intersect(zone, w.rect)) {
                    next_overlap.insert(inst.monitor.hmonitor_raw);
                }
            }
            if matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
                && mcfg.adaptive_compact_bar
                && open_states
                    .iter()
                    .any(|&w| window_triggers_compact_bar_on_monitor(w, &inst.monitor))
            {
                next_open_windows.insert(inst.monitor.hmonitor_raw);
            }
        }
        let changed = next_overlap != self.monitors_with_dock_overlap
            || next_open_windows != self.monitors_with_open_windows;
        self.monitors_with_dock_overlap = next_overlap;
        self.monitors_with_open_windows = next_open_windows;
        changed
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
        if self.window_preview.needs_state_tick(cursor_screen) {
            return true;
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
        let flash_cleared = self.clear_foreground_and_stale_flashing();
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
        changed || flash_cleared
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
        if self.window_preview.owns_hwnd(hwnd_raw) {
            match self.window_preview.handle_mouse(hwnd_raw, msg, x_px, y_px) {
                PreviewMouseOutcome::None => {}
                PreviewMouseOutcome::FocusedWindow(hwnd) => {
                    self.flashing_hwnds.remove(&hwnd);
                }
                PreviewMouseOutcome::ClosedWindow(hwnd) => {
                    self.flashing_hwnds.remove(&hwnd);
                    out.push(DockEvent::CloseAppWindow { hwnd });
                }
            }
            return out;
        }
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
        if self.stacks_flyout.owns_hwnd(hwnd_raw) {
            let _ = self
                .stacks_flyout
                .handle_mouse(hwnd_raw, msg, x_px, y_px, wheel_delta);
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
                PopupOutcome::DismissNotification(id) => {
                    self.notifications_snapshot.items.retain(|i| i.id != id);
                    self.notifications_snapshot.unread_count = self
                        .notifications_snapshot
                        .unread_count
                        .min(self.notifications_snapshot.items.len());
                    self.pending_notification_actions
                        .push(NotificationAction::Dismiss(id));
                    for inst in &mut self.instances {
                        inst.force_redraw = true;
                    }
                }
                PopupOutcome::ClearAllNotifications => {
                    self.notifications_snapshot.items.clear();
                    self.notifications_snapshot.unread_count = 0;
                    self.pending_notification_actions
                        .push(NotificationAction::ClearAll);
                    for inst in &mut self.instances {
                        inst.force_redraw = true;
                    }
                }
                PopupOutcome::OpenNativeNotifications => {
                    let _ = open_native_notification_center();
                }
                PopupOutcome::PowerAction(action) => {
                    out.push(DockEvent::PowerAction(action));
                }
            }
            return out;
        }

        let pinned_count = self.cached_dock_cfg.pinned_apps.len();
        let tray_active = self.tray_flyout.is_open_active();
        let stacks_active = self.stacks_flyout.is_open_active();
        let timers_active = self.timers.is_open_active();
        let popup_kind_active = self.widget_popup.open_kind();
        let mut dismiss_active_popup = false;
        let mut close_window_preview = false;
        let mut toggle_flyout_req: Option<(MonitorInfo, DockPosition, DockRect, f32, f32)> = None;
        let mut toggle_tray_flyout_req: Option<(MonitorInfo, DockPosition, DockRect, f32, f32)> =
            None;
        let mut switch_vdesk_delta: Option<i32> = None;
        let mut focus_toggle_clicked = false;
        let mut focus_reset_clicked = false;
        let mut toggle_stacks_flyout_req: Option<(
            String,
            MonitorInfo,
            DockPosition,
            DockRect,
            f32,
            f32,
        )> = None;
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
                let dip_x = x_px as f32 / inst.monitor.scale_factor.max(0.5);
                let dip_y = y_px as f32 / inst.monitor.scale_factor.max(0.5);
                let over_vdesk = inst.hits.iter().rev().any(|h| {
                    matches!(h.kind, HitAction::VirtualDesktops { .. })
                        && pt_in_rect(Some([dip_x, dip_y]), h.rect)
                });
                if over_vdesk && wheel_delta != 0 {
                    switch_vdesk_delta = Some(if wheel_delta > 0 { -1 } else { 1 });
                    continue;
                }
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

            if should_consider_dismissing_popup(
                msg,
                tray_active,
                stacks_active,
                timers_active,
                popup_kind_active.is_some(),
            ) {
                let hit_kind = inst
                    .hits
                    .iter()
                    .rev()
                    .find(|h| pt_in_rect(Some([dip_x, dip_y]), h.rect))
                    .map(|h| &h.kind);
                let keeps_same_toggle = msg == WM_LBUTTONDOWN
                    && match hit_kind {
                        Some(HitAction::TrayOverflow { .. }) => tray_active,
                        Some(HitAction::FolderStack { .. }) => stacks_active,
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
                        Some(HitAction::Notifications { .. }) => {
                            popup_kind_active == Some(WidgetPopupKind::Notifications)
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
                        close_window_preview = true;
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
                            close_window_preview = true;
                            if exec == "miniglass://settings" {
                                out.push(DockEvent::OpenSettings);
                            } else if let Some(hwnd) = running_hwnd {
                                self.flashing_hwnds.remove(hwnd);
                                activate_or_toggle_window(*hwnd);
                            } else {
                                launch_app(exec, args);
                            }
                        }
                        HitAction::RunningWin { hwnd, .. } => {
                            close_window_preview = true;
                            self.flashing_hwnds.remove(hwnd);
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
                        HitAction::Notifications { .. } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_widget_popup_req = Some((
                                    WidgetPopupKind::Notifications,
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
                        HitAction::FolderStack { widget_id } => {
                            if let Some(rect) = inst.last_rect {
                                toggle_stacks_flyout_req = Some((
                                    widget_id.clone(),
                                    inst.monitor.clone(),
                                    inst.cached_mcfg.position,
                                    rect,
                                    h.rect[0] + h.rect[2] * 0.5,
                                    h.rect[1] + h.rect[3] * 0.5,
                                ));
                            }
                        }
                        HitAction::VirtualDesktops { .. } => {
                            let count = self.virtual_desktops.count.max(1);
                            let cur = self.virtual_desktops.current_index;
                            let delta = if cur + 1 < count {
                                1
                            } else if cur > 0 {
                                -(cur as i32)
                            } else {
                                1
                            };
                            switch_vdesk_delta = Some(delta);
                        }
                        HitAction::FocusTogglePause { .. } => {
                            focus_toggle_clicked = true;
                        }
                        HitAction::FocusReset { .. } => {
                            focus_reset_clicked = true;
                        }
                    }
                }
            } else if msg == WM_RBUTTONUP {
                close_window_preview = true;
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
                        if let Some(choice) = show_dock_app_menu(
                            &self.device,
                            &self.last_menu_theme,
                            &target,
                            self.language,
                        ) {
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
                        if let Some(choice) = show_dock_app_menu(
                            &self.device,
                            &self.last_menu_theme,
                            &target,
                            self.language,
                        ) {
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
                        | HitAction::Notifications { .. }
                        | HitAction::TrayOverflow { .. }
                        | HitAction::Settings { .. }
                        | HitAction::Power { .. }
                        | HitAction::CustomButton { .. }
                        | HitAction::FolderStack { .. }
                        | HitAction::VirtualDesktops { .. }
                        | HitAction::FocusTogglePause { .. }
                        | HitAction::FocusReset { .. }),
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
                            HitAction::Notifications { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::Notifications)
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
                            HitAction::FolderStack { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::FolderStack)
                            }
                            HitAction::VirtualDesktops { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::VirtualDesktops)
                            }
                            HitAction::FocusTogglePause { widget_id }
                            | HitAction::FocusReset { widget_id } => {
                                (widget_id.clone(), DockWidgetKind::FocusMode)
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
                        if let Some(choice) = show_dock_widget_menu(
                            &self.device,
                            &self.last_menu_theme,
                            &wcfg,
                            mcfg,
                            self.language,
                        ) {
                            push_context_choice_event(choice, &mon_id, Some((wid, wkind)), &mut out);
                        }
                    }
                    Some(HitAction::Launcher) | None => {
                        if let Some(choice) = show_general_dock_menu(
                            &self.device,
                            &self.last_menu_theme,
                            mcfg,
                            self.widgets_edit_mode,
                            self.language,
                        ) {
                            push_context_choice_event(choice, &mon_id, None, &mut out);
                        }
                    }
                }
            }
        }

        if let Some(delta) = switch_vdesk_delta {
            if switch_virtual_desktop(delta) {
                self.virtual_desktops = query_virtual_desktops();
                self.last_vd_poll = Instant::now();
                for inst in &mut self.instances {
                    inst.force_redraw = true;
                }
            }
        }
        if focus_toggle_clicked {
            self.focus_state.toggle_pause();
            self.pending_focus_actions.push(FocusAction::TogglePause);
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
        if focus_reset_clicked {
            self.focus_state.reset();
            self.pending_focus_actions.push(FocusAction::Reset);
            for inst in &mut self.instances {
                inst.force_redraw = true;
            }
        }
        if close_window_preview {
            self.window_preview.close_immediately();
        }
        if dismiss_active_popup {
            self.close_all_popups();
        }
        if let Some((mon, pos, dock_rect, cx, cy)) = toggle_flyout_req {
            self.window_preview.close_immediately();
            self.tray_flyout.close_immediately();
            self.stacks_flyout.close_immediately();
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
            self.window_preview.close_immediately();
            self.timers.close_immediately();
            self.stacks_flyout.close_immediately();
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
        if let Some((widget_id, mon, pos, dock_rect, cx, cy)) = toggle_stacks_flyout_req {
            self.window_preview.close_immediately();
            self.timers.close_immediately();
            self.tray_flyout.close_immediately();
            self.widget_popup.close_immediately();
            let stack_cfg = self
                .cached_dock_cfg
                .stacks
                .iter()
                .find(|s| s.id == widget_id)
                .or_else(|| self.cached_dock_cfg.stacks.first())
                .cloned()
                .unwrap_or_else(DockStackConfig::default);
            let bd = self
                .backdrop_for_monitor(&mon.id)
                .or_else(|| self.backdrop_for_rect(mon.x, mon.y, mon.width, mon.height))
                .cloned();
            let _ = self.stacks_flyout.toggle_flyout(
                &self.device,
                &stack_cfg,
                &mon,
                pos,
                dock_rect,
                cx,
                cy,
                bd.as_ref(),
            );
        }
        if let Some((kind, mon, pos, dock_rect, cx, cy)) = toggle_widget_popup_req {
            self.window_preview.close_immediately();
            if kind == WidgetPopupKind::SystemBattery {
                self.last_system_battery = query_system_battery_status();
                self.last_system_battery_poll = Instant::now();
            } else if kind == WidgetPopupKind::Notifications
                && self.widget_popup.open_kind() != Some(WidgetPopupKind::Notifications)
            {
                self.notifications_snapshot.unread_count = 0;
                self.pending_notification_actions
                    .push(NotificationAction::MarkAllRead);
                for inst in &mut self.instances {
                    inst.force_redraw = true;
                }
            }
            self.timers.close_immediately();
            self.tray_flyout.close_immediately();
            self.stacks_flyout.close_immediately();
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

        if self.cached_dock_cfg != cfg.dock {
            self.cached_dock_cfg = cfg.dock.clone();
        }
        self.language = cfg.language;
        self.last_menu_theme = GlassMenuTheme {
            tokens: tokens.clone(),
            accent,
            opacity: cfg.glass.effective_popups(),
        };
        self.widgets_edit_mode = cfg.widgets.edit_mode;
        self.timers.sync_alarms_from_config(&cfg.dock.alarms);

        // Drain any WM_DROPFILES captured by a dock surface's WndProc callback.
        let surface_drops: Vec<QueuedFileDrop> = match self.queued_surface_drops.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(_) => Vec::new(),
        };
        for drop_req in surface_drops {
            let _ = self.process_file_drop(drop_req.hwnd_raw, drop_req.pt_px, &drop_req.files, cfg);
        }

        // Drain any WM_MBUTTONUP close clicks captured by the preview popup callback.
        let closed_from_preview = self.window_preview.drain_queued_middle_clicks();
        if !closed_from_preview.is_empty() {
            for hwnd in closed_from_preview {
                self.flashing_hwnds.remove(&hwnd);
            }
            let _ = self.refresh_running_windows();
        }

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
        let now_str =
            current_clock_strings(cfg.dock.clock_24h, cfg.dock.clock_show_seconds, cfg.language);
        let (timer_badge, timer_active) =
            self.timers.pill_badge(self.active_alarm_label.as_deref());

        let popup_opacity = cfg.glass.effective_popups();
        if !self.external_focus_managed {
            self.focus_state.set_durations(FocusDurations {
                work_min: cfg.focus.work_minutes,
                short_break_min: cfg.focus.short_break_minutes,
                long_break_min: cfg.focus.long_break_minutes,
                sessions_before_long_break: cfg.focus.sessions_before_long_break,
            });
            if self.focus_state.is_running() {
                let _ = self.focus_state.tick(Duration::from_secs_f32(dt.clamp(0.0, 0.2)));
                any_animating = true;
            }
        }
        let per_inst_cfgs: Vec<_> = self
            .instances
            .iter()
            .map(|inst| {
                let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
                let effective_widgets = mcfg.effective_widgets(&cfg.dock.custom_buttons);
                (mcfg, effective_widgets)
            })
            .collect();
        let has_vdesk_widget = per_inst_cfgs.iter().any(|(_, widgets)| {
            widgets
                .iter()
                .any(|w| w.visible && w.kind == DockWidgetKind::VirtualDesktops)
        });
        if has_vdesk_widget && self.last_vd_poll.elapsed() >= Duration::from_millis(1500) {
            self.virtual_desktops = query_virtual_desktops();
            self.last_vd_poll = Instant::now();
        }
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
        if self.stacks_flyout.is_visible() {
            any_animating |= self.stacks_flyout.render_flyout(
                cfg.language,
                tokens,
                accent,
                popup_opacity,
                time_sec,
                dt,
            )?;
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
                notifications: &self.notifications_snapshot,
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
        if self.album_art_sig != album_sig {
            self.album_art_sig = album_sig.clone();
            self.album_art_rgba = media.thumbnail_bytes.as_ref().and_then(|bytes| {
                let img = image::load_from_memory(bytes).ok()?.to_rgba8();
                let (aw, ah) = img.dimensions();
                Some((aw, ah, img.into_raw()))
            });
        }

        for (inst, (mcfg, effective_widgets)) in
            self.instances.iter_mut().zip(per_inst_cfgs)
        {
            if inst.drop_files_enabled != cfg.dock.enable_drag_drop {
                inst.surface.enable_drop_files(cfg.dock.enable_drag_drop);
                inst.drop_files_enabled = cfg.dock.enable_drag_drop;
            }
            if inst.last_album_sig != album_sig {
                inst.last_album_sig = album_sig.clone();
                inst.album_art_bmp = self.album_art_rgba.as_ref().and_then(|(aw, ah, rgba)| {
                    create_bitmap_from_rgba(&inst.surface.d2d_ctx, *aw, *ah, rgba)
                });
            }
            if inst.cached_mcfg != mcfg {
                inst.force_redraw = true;
            }
            inst.cached_mcfg = mcfg.clone();
            let scfg = surface_cfg(&mcfg);
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);

            let mon_fullscreen = fullscreen.is_fullscreen_on_monitor(inst.monitor.hmonitor_raw);
            let has_open_window = self
                .monitors_with_open_windows
                .contains(&inst.monitor.hmonitor_raw);
            let compact_target =
                if is_adaptive_compact_active(&mcfg, mon_fullscreen, has_open_window) {
                    1.0
                } else {
                    0.0
                };
            inst.compact_morph_spring.set_target(compact_target);
            let morph_animating = inst.compact_morph_spring.step_with_epsilon(dt, 0.002, 0.01);
            if morph_animating {
                any_animating = true;
            }
            let morph = inst.compact_morph_spring.value.clamp(0.0, 1.0);

            let island_base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surf_thick,
                0.0,
            );
            let compact_base_rect = compute_compact_bar_rect(&inst.monitor, &mcfg, 0.0);
            let base_rect = if morph <= 0.0005 {
                island_base_rect
            } else if morph >= 0.9995 {
                compact_base_rect
            } else {
                lerp_dock_rect(island_base_rect, compact_base_rect, morph)
            };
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

            let island_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                len_dip,
                surf_thick,
                inst.hide_spring.value,
            );
            let compact_rect =
                compute_compact_bar_rect(&inst.monitor, &mcfg, inst.hide_spring.value);
            let target_rect = if morph <= 0.0005 {
                island_rect
            } else if morph >= 0.9995 {
                compact_rect
            } else {
                lerp_dock_rect(island_rect, compact_rect, morph)
            };

            let mut bounds_animating = false;
            if morph_animating {
                inst.pos_x_spring.snap(target_rect.x as f32);
                inst.pos_y_spring.snap(target_rect.y as f32);
                inst.width_spring.snap(target_rect.width as f32);
                inst.height_spring.snap(target_rect.height as f32);
                bounds_animating = true;
            } else {
                inst.pos_x_spring.set_target(target_rect.x as f32);
                inst.pos_y_spring.set_target(target_rect.y as f32);
                inst.width_spring.set_target(target_rect.width as f32);
                inst.height_spring.set_target(target_rect.height as f32);

                bounds_animating |= inst.pos_x_spring.step_with_epsilon(dt, 0.35, 1.5);
                bounds_animating |= inst.pos_y_spring.step_with_epsilon(dt, 0.35, 1.5);
                bounds_animating |= inst.width_spring.step_with_epsilon(dt, 0.35, 1.5);
                bounds_animating |= inst.height_spring.step_with_epsilon(dt, 0.35, 1.5);
                if bounds_animating {
                    any_animating = true;
                }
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
                mcfg.scale,
                time_sec,
                inst.hover_spring.value,
                inst.cursor_local,
                morph,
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
                morph.to_bits().hash(&mut h);
                inst.app_overlap_blend.to_bits().hash(&mut h);
                inst.backdrop_version.hash(&mut h);
                cfg.dock.icon_size.to_bits().hash(&mut h);
                cfg.dock.clock_24h.hash(&mut h);
                cfg.dock.clock_show_seconds.hash(&mut h);
                cfg.dock.show_lyrics_in_dock.hash(&mut h);
                cfg.dock.weather_fahrenheit.hash(&mut h);
                cfg.dock.show_attention_badges.hash(&mut h);
                cfg.dock.show_progress_indicators.hash(&mut h);
                if cfg.dock.show_attention_badges && !self.flashing_hwnds.is_empty() {
                    let mut sorted_flashing: Vec<isize> =
                        self.flashing_hwnds.iter().copied().collect();
                    sorted_flashing.sort_unstable();
                    sorted_flashing.hash(&mut h);
                    ((time_sec * 15.0).round() as i32).hash(&mut h);
                }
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
                    ((time_sec * 15.0).round() as i32).hash(&mut h);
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
                self.notifications_snapshot.unread_count.hash(&mut h);
                self.virtual_desktops.current_index.hash(&mut h);
                self.virtual_desktops.count.hash(&mut h);
                self.virtual_desktops.current_name().hash(&mut h);
                std::mem::discriminant(&self.focus_state.phase()).hash(&mut h);
                self.focus_state.is_paused().hash(&mut h);
                self.focus_state.remaining().as_secs().hash(&mut h);
                if cfg.enable_audio_visualizer && media.is_playing {
                    for band in &self.audio_spectrum {
                        ((band * 32.0).round() as i32).hash(&mut h);
                    }
                }
                h.finish()
            };

            if !inst.force_redraw
                && !inst.was_internal_animating
                && !bounds_animating
                && !morph_animating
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
            let stacks_open = self.stacks_flyout.is_open_active()
                && self.stacks_flyout.active_monitor_id() == Some(inst.monitor.id.as_str());
            hover_weights.insert(
                "_stacks_flyout_open".into(),
                if stacks_open { 1.0 } else { 0.0 },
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
            let notif_open = self.widget_popup.open_kind() == Some(WidgetPopupKind::Notifications)
                && self.widget_popup.active_monitor_id() == Some(inst.monitor.id.as_str());
            hover_weights.insert(
                "_notif_popup_open".into(),
                if notif_open { 1.0 } else { 0.0 },
            );
            hover_weights.insert(
                "_notif_unread_count".into(),
                self.notifications_snapshot.unread_count as f32,
            );
            let last_pinned_slots = &mut inst.last_pinned_slots;
            last_pinned_slots.clear();
            let last_apps_strip_rect = &mut inst.last_apps_strip_rect;
            let album_bmp = inst.album_art_bmp.as_ref();
            let mut frame_animating = false;

            let attention_pulse = if cfg.dock.show_attention_badges && !self.flashing_hwnds.is_empty() {
                (time_sec * 4.5).sin() * 0.5 + 0.5
            } else {
                0.0
            };

            let battery_pulse = if cfg.battery.enabled
                && cfg
                    .battery
                    .visible_sorted_devices(&battery.devices)
                    .iter()
                    .any(|d| !d.is_charging && d.percentage <= cfg.battery.get_device_thresholds(&d.id).1)
            {
                (time_sec * 4.2).sin() * 0.5 + 0.5
            } else {
                0.0
            };

            let extra_state = DockExtraState {
                virtual_desktops: &self.virtual_desktops,
                focus: &self.focus_state,
                audio_spectrum: &self.audio_spectrum,
            };
            let outcome = inst.surface.render_frame_deferred_commit(&[glass], |ctx, dip_w, dip_h| {
                draw_dock_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    mcfg.position,
                    &mcfg,
                    morph,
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
                    &self.flashing_hwnds,
                    attention_pulse,
                    timer_badge.as_deref(),
                    timer_active,
                    cursor_dip,
                    max_mag,
                    dt,
                    drag_ref,
                    last_pinned_slots,
                    last_apps_strip_rect,
                    hits,
                    icon_cache,
                    hover_weights,
                    &extra_state,
                    &mut frame_animating,
                );
            })?;
            if outcome == miniglass_render::RenderOutcome::DeviceLost {
                break;
            }
            inst.was_internal_animating = frame_animating;
            any_animating |= frame_animating;
            inst.last_render_hash = render_hash;
            inst.force_redraw = false;
        }

        // Update live DWM window hover preview popup
        let other_popup_open = self.tray_flyout.is_open_active()
            || self.stacks_flyout.is_open_active()
            || self.timers.is_open_active()
            || self.widget_popup.is_open_active();
        let any_drag_active = self
            .instances
            .iter()
            .any(|inst| inst.drag_state.as_ref().is_some_and(|d| d.active));
        let allow_preview =
            cfg.dock.show_window_previews && !other_popup_open && !any_drag_active;

        let mut hover_target: Option<PreviewHoverTarget> = None;
        if allow_preview {
            for inst in &self.instances {
                if inst.hide_spring.value > 0.25 {
                    continue;
                }
                let (Some(cursor_dip), Some(dock_rect)) = (inst.cursor_local, inst.last_rect) else {
                    continue;
                };
                let Some(hit) = inst
                    .hits
                    .iter()
                    .rev()
                    .find(|h| pt_in_rect(Some(cursor_dip), h.rect))
                else {
                    continue;
                };
                let scale = inst.monitor.scale_factor.max(0.5);
                let icon_rect_px = [
                    dock_rect.x + (hit.rect[0] * scale).round() as i32,
                    dock_rect.y + (hit.rect[1] * scale).round() as i32,
                    dock_rect.x + ((hit.rect[0] + hit.rect[2]) * scale).round() as i32,
                    dock_rect.y + ((hit.rect[1] + hit.rect[3]) * scale).round() as i32,
                ];
                let (app_key, matched_windows): (String, Vec<&RunningWindow>) = match &hit.kind {
                    HitAction::PinnedApp { pinned_index, id, .. } => {
                        let Some(papp) = cfg.dock.pinned_apps.get(*pinned_index) else {
                            continue;
                        };
                        (
                            format!("pin:{id}"),
                            windows_for_pinned_app(papp, &self.running_windows),
                        )
                    }
                    HitAction::RunningWin {
                        hwnd,
                        exe_path,
                        aumid,
                        ..
                    } => {
                        let group_key = aumid
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|s| format!("aumid:{}", s.to_ascii_lowercase()))
                            .or_else(|| {
                                (!exe_path.is_empty())
                                    .then(|| format!("exe:{}", exe_path.to_ascii_lowercase()))
                            })
                            .unwrap_or_else(|| format!("hwnd:{hwnd}"));
                        (
                            group_key,
                            windows_for_running_window(
                                *hwnd,
                                exe_path,
                                aumid.as_deref(),
                                &self.running_windows,
                            ),
                        )
                    }
                    _ => continue,
                };
                if !matched_windows.is_empty() {
                    let entries: Vec<PreviewWindowEntry> = matched_windows
                        .into_iter()
                        .map(|w| PreviewWindowEntry {
                            hwnd_raw: w.hwnd_raw,
                            title: w.title.clone(),
                            is_minimized: w.is_minimized,
                            is_foreground: w.is_foreground,
                        })
                        .collect();
                    hover_target = Some(PreviewHoverTarget {
                        app_key,
                        monitor: inst.monitor.clone(),
                        dock_position: inst.cached_mcfg.position,
                        dock_rect,
                        anchor_x_dip: hit.rect[0] + hit.rect[2] * 0.5,
                        anchor_y_dip: hit.rect[1] + hit.rect[3] * 0.5,
                        icon_rect_px,
                        windows: entries,
                    });
                    break;
                }
            }
        }

        let preview_backdrop = hover_target
            .as_ref()
            .and_then(|t| {
                self.backdrop_for_monitor(&t.monitor.id).or_else(|| {
                    self.backdrop_for_rect(
                        t.monitor.x,
                        t.monitor.y,
                        t.monitor.width,
                        t.monitor.height,
                    )
                })
            })
            .cloned();
        if self.window_preview.update_hover(
            &self.device,
            allow_preview,
            hover_target,
            cursor_screen,
            preview_backdrop.as_ref(),
        )? {
            any_animating = true;
        }
        if self.window_preview.is_visible() {
            any_animating |= self
                .window_preview
                .render(tokens, accent, popup_opacity, time_sec, dt)?;
        }

        Ok(any_animating)
    }
}

fn should_consider_dismissing_popup(
    msg: u32,
    tray_active: bool,
    stacks_active: bool,
    timers_active: bool,
    popup_open: bool,
) -> bool {
    (msg == WM_LBUTTONDOWN || msg == WM_RBUTTONUP)
        && (tray_active || stacks_active || timers_active || popup_open)
}

#[allow(clippy::too_many_arguments)]
fn make_dock_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    dock_opacity: f32,
    sw: f32,
    sh: f32,
    scale_factor: f32,
    dock_scale: f32,
    time_sec: f32,
    hover: f32,
    cursor_local: Option<[f32; 2]>,
    compact_morph: f32,
) -> GlassUniforms {
    let m = compact_morph.clamp(0.0, 1.0);
    let pad_px = SHADOW_PAD_DIP * (1.0 - m) * dock_scale.clamp(0.65, 1.8) * scale_factor;
    let cap_w_px = (sw - pad_px * 2.0).max(20.0);
    let cap_h_px = (sh - pad_px * 2.0).max(20.0);
    let base_radius_px = (cap_w_px.min(cap_h_px) * 0.5).min(tokens.corner_radius * scale_factor);
    let cap_radius_px = base_radius_px * (1.0 - m);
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
    fn collect_work_area_updates_backs_off_after_repeated_os_reverts() {
        let mut mon = sample_monitor();
        mon.work_width = mon.width;
        mon.work_height = mon.height;

        let mut cfg = MiniGlassConfig::default();
        cfg.dock.enabled = true;
        cfg.dock.default_monitor.enabled = true;
        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;

        let device = RenderDevice::new().expect("d3d device");
        let mut dock = DockController::new(device);

        let t0 = Instant::now();
        // Attempt 1..3 succeed at 1.3s intervals
        assert!(dock.collect_work_area_updates(&cfg, &[mon.clone()], t0).2);
        assert!(dock
            .collect_work_area_updates(&cfg, &[mon.clone()], t0 + Duration::from_millis(1300))
            .2);
        assert!(dock
            .collect_work_area_updates(&cfg, &[mon.clone()], t0 + Duration::from_millis(2600))
            .2);

        // Attempt 4 at +1.3s is suppressed by 30s backoff
        assert!(!dock
            .collect_work_area_updates(&cfg, &[mon.clone()], t0 + Duration::from_millis(3900))
            .2);

        // After 30s backoff elapses, it retries once
        assert!(dock
            .collect_work_area_updates(&cfg, &[mon], t0 + Duration::from_secs(33))
            .2);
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
        // Bottom-left and bottom-right corners outside the centered dock span must NOT reveal.
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([100, 1439]),
            false,
            true
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([2460, 1439]),
            false,
            true
        ));
        // Inside horizontal span, 15px from bottom edge must NOT reveal when hidden.
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 1425]),
            false,
            true
        ));
        // Inside horizontal span, within 4px of bottom edge DOES reveal.
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 1438]),
            false,
            true
        ));
        // Once revealed, cursor inside dock or in the edge_margin gap stays revealed.
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([base_rect.x + 100, base_rect.y + 10]),
            false,
            false
        ));
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 1435]),
            false,
            false
        ));
        // Once revealed, moving to bottom-left outside the dock span hides it.
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([100, 1439]),
            false,
            false
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([1280, 1438]),
            true,
            false
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([-100, 1438]),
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
        // Top-left corner outside vertical dock span must NOT reveal.
        assert!(compute_should_hide(
            &mon,
            &cfg,
            left_rect,
            Some([2, 50]),
            false,
            true
        ));
        // Inside vertical dock span at left edge DOES reveal.
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            left_rect,
            Some([2, 720]),
            false,
            true
        ));
        assert!(compute_should_hide(
            &mon,
            &cfg,
            left_rect,
            Some([400, 720]),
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

        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 1438]), &no_fs));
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
                Some([1280, 1438]),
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
            ..Default::default()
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
            ..Default::default()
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
    fn unfocused_fullscreen_monitor_keeps_compact_bar_hidden_when_focus_moves() {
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
        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;
        cfg.dock.default_monitor.adaptive_compact_bar = true;
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let hw = HardwareSnapshot::default();
        let media = MediaSnapshot::default();

        let mut dock = DockController::new(dev);
        dock.sync_monitors(&cfg, &[mon1, mon2])
            .expect("sync dual monitor docks");
        dock.monitors_with_open_windows.insert(111);
        dock.monitors_with_open_windows.insert(222);

        let unfocused_fs_mon1 = FullscreenReport {
            state: miniglass_core::FullscreenState::Normal,
            monitor_hmon: None,
            fullscreen_monitors: vec![111],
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
                &unfocused_fs_mon1,
            )
            .expect("render dual monitor with unfocused fullscreen");
        assert!(dock.instances[0].hide_spring.target > 0.5);
        assert!(dock.instances[0].compact_morph_spring.target < 0.5);
        assert!(dock.instances[1].hide_spring.target < 0.5);
        assert!(dock.instances[1].compact_morph_spring.target > 0.5);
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

    #[test]
    fn extract_title_progress_parses_standard_patterns_and_rejects_invalid() {
        assert!((extract_title_progress("42% - Downloading update").unwrap() - 0.42).abs() < 1e-4);
        assert!((extract_title_progress("Copying files (78%)").unwrap() - 0.78).abs() < 1e-4);
        assert!((extract_title_progress("Archive (progress 78%)").unwrap() - 0.78).abs() < 1e-4);
        assert!((extract_title_progress("65% complete").unwrap() - 0.65).abs() < 1e-4);
        assert!((extract_title_progress("[99.5%] Steam").unwrap() - 0.995).abs() < 1e-4);
        assert!((extract_title_progress("0% - Starting").unwrap() - 0.0).abs() < 1e-4);
        assert!((extract_title_progress("100% done").unwrap() - 1.0).abs() < 1e-4);

        assert_eq!(extract_title_progress("Visual Studio Code"), None);
        assert_eq!(extract_title_progress("Zoom 150%"), None);
        assert_eq!(extract_title_progress("Sale -25% off"), None);
        assert_eq!(extract_title_progress("foo50%bar"), None);
        assert_eq!(extract_title_progress("Only % symbol"), None);
    }

    #[test]
    fn flashing_hwnds_tracks_marks_and_autoclears_on_foreground_or_close() {
        let dev = RenderDevice::new().expect("render device");
        let mut dock = DockController::new(dev);

        dock.running_windows = vec![
            RunningWindow {
                hwnd_raw: 101,
                title: "Discord".into(),
                exe_path: r"C:\Apps\Discord.exe".into(),
                aumid: None,
                is_foreground: false,
                is_minimized: false,
                rect: [0, 0, 800, 600],
            },
            RunningWindow {
                hwnd_raw: 202,
                title: "Slack".into(),
                exe_path: r"C:\Apps\Slack.exe".into(),
                aumid: None,
                is_foreground: false,
                is_minimized: true,
                rect: [0, 0, 800, 600],
            },
        ];
        assert_eq!(dock.running_windows_snapshot().len(), 2);

        dock.mark_window_flashing(101, true);
        dock.mark_window_flashing(202, true);
        assert!(dock.is_window_flashing(101));
        assert!(dock.is_window_flashing(202));

        // Explicit clear removes 202
        dock.mark_window_flashing(202, false);
        assert!(!dock.is_window_flashing(202));
        assert!(dock.is_window_flashing(101));

        // Becoming foreground auto-clears 101
        dock.running_windows[0].is_foreground = true;
        assert!(dock.clear_foreground_and_stale_flashing());
        assert!(!dock.is_window_flashing(101));

        // Marking an already-foreground window does not stick
        dock.mark_window_flashing(101, true);
        assert!(!dock.is_window_flashing(101));

        // Stale HWND no longer in running_windows is also purged
        dock.mark_window_flashing(999, true);
        assert!(dock.is_window_flashing(999));
        assert!(dock.clear_foreground_and_stale_flashing());
        assert!(!dock.is_window_flashing(999));
    }

    #[test]
    fn dropped_exe_on_apps_strip_emits_pin_event_and_deduplicates_in_config() {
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
            .expect("render dock");

        let hwnd_raw = dock.instances[0].surface.hwnd.0 as isize;
        let strip = dock.instances[0].last_apps_strip_rect;
        assert!(strip[2] > 0.0 && strip[3] > 0.0);

        // Drop an .exe onto empty space inside the apps strip (to the right of the last pinned icon)
        let drop_pt_px = [
            (strip[0] + strip[2] - 2.0).round() as i32,
            (strip[1] + strip[3] * 0.5).round() as i32,
        ];
        // Clear any hit directly at that point to ensure we test the apps strip drop branch
        dock.instances[0].hits.clear();
        let handled = dock.process_file_drop(
            hwnd_raw,
            drop_pt_px,
            &[r"C:\Tools\MyEditor.exe".to_string()],
            &cfg,
        );
        assert!(handled);

        let events = dock.take_pending_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            DockEvent::PinRunningApp { name, exec_path, .. }
                if name == "MyEditor" && exec_path == r"C:\Tools\MyEditor.exe"
        ));

        // Applying once pins the app; applying again returns false (no duplicate)
        assert!(apply_dock_event(&mut cfg, &events[0]));
        assert!(cfg
            .dock
            .pinned_apps
            .iter()
            .any(|p| p.exec_path == r"C:\Tools\MyEditor.exe"));
        assert!(!apply_dock_event(&mut cfg, &events[0]));

        // Dropping a non-exe/non-lnk file on empty strip does not pin
        let ignored = dock.process_file_drop(
            hwnd_raw,
            drop_pt_px,
            &[r"C:\Docs\readme.txt".to_string()],
            &cfg,
        );
        assert!(!ignored);
        assert!(dock.take_pending_events().is_empty());
    }

    #[test]
    fn notifications_widget_has_nonzero_size_and_toggles_cleanly() {
        let mut cfg = MiniGlassConfig::default();
        let w = DockWidgetConfig {
            id: "notifications".into(),
            kind: DockWidgetKind::Notifications,
            zone: DockZone::Right,
            visible: true,
            ..Default::default()
        };
        let sys_batt = SystemBatteryStatus::default();
        assert_eq!(
            horizontal_widget_width_dip(
                &w,
                &cfg,
                false,
                &MediaSnapshot::default(),
                None,
                &WeatherSnapshot::default(),
                &BatterySnapshot::default(),
                &sys_batt,
                None,
                200.0,
            ),
            32.0
        );
        assert_eq!(
            vertical_widget_height_dip(&w, &cfg, &BatterySnapshot::default(), &sys_batt, None),
            32.0
        );

        // Toggle on -> visible, toggle again -> hidden
        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::AddDockWidget {
                monitor_id: "DISPLAY1".into(),
                kind: DockWidgetKind::Notifications,
            }
        ));
        assert!(cfg
            .dock
            .config_for_monitor("DISPLAY1")
            .effective_widgets(&cfg.dock.custom_buttons)
            .iter()
            .any(|ew| ew.kind == DockWidgetKind::Notifications && ew.visible));

        assert!(apply_dock_event(
            &mut cfg,
            &DockEvent::AddDockWidget {
                monitor_id: "DISPLAY1".into(),
                kind: DockWidgetKind::Notifications,
            }
        ));
        assert!(!cfg
            .dock
            .config_for_monitor("DISPLAY1")
            .effective_widgets(&cfg.dock.custom_buttons)
            .iter()
            .any(|ew| ew.kind == DockWidgetKind::Notifications && ew.visible));
    }

    #[test]
    fn adaptive_compact_bar_work_area_and_morph_geometry_work() {
        let mon = sample_monitor();
        let mut cfg = MiniGlassConfig::default();
        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;
        cfg.dock.default_monitor.adaptive_compact_bar = true;

        assert!(is_adaptive_compact_active(
            &cfg.dock.default_monitor,
            false,
            true
        ));
        assert!(!is_adaptive_compact_active(
            &cfg.dock.default_monitor,
            false,
            false
        ));
        assert!(!is_adaptive_compact_active(
            &cfg.dock.default_monitor,
            true,
            true
        ));

        let compact_wa = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("compact work area");
        assert_eq!(compact_wa.bottom, mon.y + mon.height - 44);

        cfg.dock.default_monitor.adaptive_compact_bar = false;
        assert!(!is_adaptive_compact_active(
            &cfg.dock.default_monitor,
            false,
            true
        ));
        let island_wa = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("island work area");
        assert_eq!(island_wa.bottom, mon.y + mon.height - 76);

        let scfg = surface_cfg(&cfg.dock.default_monitor);
        let island = compute_dock_rect(&mon, &scfg, 760.0, surface_thick_dip(false), 0.0);
        let compact = compute_compact_bar_rect(&mon, &cfg.dock.default_monitor, 0.0);
        assert_eq!(compact.x, mon.x);
        assert_eq!(compact.width, mon.width);
        assert_eq!(compact.height, 44);
        assert_eq!(compact.y, mon.y + mon.height - 44);

        assert_eq!(lerp_dock_rect(island, compact, 0.0), island);
        assert_eq!(lerp_dock_rect(island, compact, 1.0), compact);
        let mid = lerp_dock_rect(island, compact, 0.5);
        assert!(mid.width > island.width && mid.width < compact.width);
        assert!(mid.y > island.y && mid.y < compact.y);
    }

    #[test]
    fn compact_bar_triggers_only_for_maximized_or_fullscreen_windows() {
        let mon = sample_monitor(); // 2560x1440 at (0, 0)
        let mut mon2 = sample_monitor();
        mon2.id = "DISPLAY2".into();
        mon2.x = 2560;

        // Small centered installer dialog must NOT trigger.
        let small_dialog = OpenWindowRect {
            rect: [900, 500, 1660, 850],
            is_maximized: false,
        };
        assert!(!window_triggers_compact_bar_on_monitor(small_dialog, &mon));

        // Large non-maximized floating window (~70% screen) must NOT trigger.
        let floating_window = OpenWindowRect {
            rect: [200, 100, 2000, 1100],
            is_maximized: false,
        };
        assert!(!window_triggers_compact_bar_on_monitor(floating_window, &mon));

        // Maximized window on mon DOES trigger mon, and border spill onto mon2 does NOT trigger mon2.
        let maximized = OpenWindowRect {
            rect: [-8, -8, 2568, 1404],
            is_maximized: true,
        };
        assert!(window_triggers_compact_bar_on_monitor(maximized, &mon));
        assert!(!window_triggers_compact_bar_on_monitor(maximized, &mon2));

        // Borderless fullscreen / full-work-area window without WS_MAXIMIZE DOES trigger.
        let borderless_full = OpenWindowRect {
            rect: [0, 0, 2560, 1396],
            is_maximized: false,
        };
        assert!(window_triggers_compact_bar_on_monitor(borderless_full, &mon));
    }

    #[test]
    fn sync_monitors_closes_widget_popup_when_dock_disabled() {
        let dev = RenderDevice::new().expect("render device");
        let mon = sample_monitor();
        let mut dock = DockController::new(dev);
        let dock_rect = DockRect {
            x: 600,
            y: 1360,
            width: 800,
            height: 76,
        };
        dock.widget_popup
            .toggle_popup(
                &dock.device,
                WidgetPopupKind::Clock,
                &mon,
                DockPosition::Bottom,
                dock_rect,
                400.0,
                38.0,
                None,
            )
            .expect("open widget popup");
        assert!(dock.widget_popup.is_visible());

        let mut cfg = MiniGlassConfig::default();
        cfg.dock.enabled = false;
        let _ = dock.sync_monitors(&cfg, &[]).expect("sync disabled dock");
        assert!(!dock.widget_popup.is_visible());
    }

    #[test]
    fn click_dismiss_condition_includes_stacks_active() {
        assert!(should_consider_dismissing_popup(WM_LBUTTONDOWN, false, true, false, false));
        assert!(should_consider_dismissing_popup(WM_RBUTTONUP, false, true, false, false));
        assert!(!should_consider_dismissing_popup(WM_LBUTTONDOWN, false, false, false, false));
        assert!(!should_consider_dismissing_popup(WM_MOUSEMOVE, true, true, true, true));
    }
}
