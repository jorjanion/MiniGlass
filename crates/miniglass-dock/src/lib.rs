pub mod layout;
pub mod windows_enum;

use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::WindowsAndMessaging::{
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

use miniglass_core::{
    adjust_master_volume, get_master_volume, restore_all_work_areas, send_media_action,
    set_monitor_work_area, toggle_master_mute, AudioStatus, DockPosition, DockVisibilityMode,
    HardwareSnapshot, MediaAction, MediaSnapshot, MiniGlassConfig, MonitorInfo, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    create_bitmap_from_hicon, create_bitmap_from_ico_bytes, draw_gear_icon, draw_glass_pill,
    draw_media_glyph, draw_speaker_icon, draw_terminal_vector_icon, draw_text,
    draw_text_centered, draw_win11_logo, CompositionSurface, MediaGlyph, RenderDevice,
    SpringValue, WindowPlacement,
};

use crate::layout::{
    compute_dock_rect, compute_reserved_work_area, DockRect,
};
use crate::windows_enum::{
    app_matches_window, activate_or_toggle_window, enumerate_running_windows, extract_window_hicon,
    launch_app, RunningWindow,
};

const MINIGLASS_ICO: &[u8] = include_bytes!("../../../assets/icons/miniglass.ico");
const SHADOW_PAD_DIP: f32 = 10.0;
const CAPSULE_THICK_DIP: f32 = 50.0;
const SURFACE_THICK_DIP: f32 = CAPSULE_THICK_DIP + SHADOW_PAD_DIP * 2.0;

fn surface_cfg(mcfg: &miniglass_core::DockMonitorConfig) -> miniglass_core::DockMonitorConfig {
    let mut c = mcfg.clone();
    c.edge_margin = (mcfg.edge_margin - SHADOW_PAD_DIP as i32).max(0);
    c
}

fn step_hover(weights: &mut HashMap<String, f32>, key: &str, hovered: bool, dt: f32, any_anim: &mut bool) -> f32 {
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

fn pt_in_rect(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[derive(Debug, Clone)]
pub enum DockEvent {
    OpenLauncher(String),
    OpenSettings,
    NextMedia,
    PrevMedia,
    PlayPauseMedia,
    VolumeChanged(AudioStatus),
}

#[derive(Debug, Clone)]
struct DockHitZone {
    rect: [f32; 4],
    kind: HitAction,
}

#[derive(Debug, Clone)]
enum HitAction {
    Launcher,
    PinnedApp { exec: String, args: String },
    RunningWin { hwnd: isize },
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    VolumeMute,
    Settings,
}

struct DockMonitorInstance {
    monitor: MonitorInfo,
    surface: CompositionSurface,
    hide_spring: SpringValue,
    hover_spring: SpringValue,
    cursor_local: Option<[f32; 2]>,
    hits: Vec<DockHitZone>,
    icon_cache: HashMap<String, ID2D1Bitmap1>,
    hover_weights: HashMap<String, f32>,
    last_work_reserved: bool,
    last_reserved_rect: Option<[i32; 4]>,
    last_length_dip: f32,
    last_rect: Option<DockRect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkAreaTransition {
    NoChange,
    ApplyNow,
    RestoreAndReapplyAll,
}

fn rect_to_arr(r: windows::Win32::Foundation::RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

fn plan_work_area_transition(
    was_reserved: bool,
    prev_rect: Option<[i32; 4]>,
    wants_reserve: bool,
    next_rect: [i32; 4],
) -> WorkAreaTransition {
    match (was_reserved, wants_reserve) {
        (false, false) => WorkAreaTransition::NoChange,
        (false, true) => WorkAreaTransition::ApplyNow,
        (true, false) => WorkAreaTransition::RestoreAndReapplyAll,
        (true, true) => {
            if prev_rect == Some(next_rect) {
                WorkAreaTransition::NoChange
            } else {
                WorkAreaTransition::RestoreAndReapplyAll
            }
        }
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
    inst.cursor_local = None;
    inst.hover_spring.set_target(0.0);
}

fn compute_should_hide(
    monitor: &MonitorInfo,
    mcfg: &miniglass_core::DockMonitorConfig,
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
        let thresh = (18.0 * monitor.scale_factor.max(1.0)).round() as i32;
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

pub struct DockController {
    device: Arc<RenderDevice>,
    instances: Vec<DockMonitorInstance>,
    running_windows: Vec<RunningWindow>,
    pub active_alarm_label: Option<String>,
}

impl Drop for DockController {
    fn drop(&mut self) {
        if self.instances.iter().any(|i| i.last_work_reserved) {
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
            active_alarm_label: None,
        }
    }

    pub fn sync_monitors(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<()> {
        if !cfg.dock.enabled {
            if self.instances.iter().any(|i| i.last_work_reserved) {
                restore_all_work_areas();
            }
            self.instances.clear();
            return Ok(());
        }

        let mut need_work_area_restore = false;
        let mut pending_apply_ids: Vec<String> = Vec::new();
        self.instances.retain(|inst| {
            let keep = monitors
                .iter()
                .any(|m| m.id == inst.monitor.id && cfg.dock.config_for_monitor(&m.id).enabled);
            if !keep && inst.last_work_reserved {
                need_work_area_restore = true;
            }
            keep
        });

        for m in monitors {
            let mcfg = cfg.dock.config_for_monitor(&m.id);
            if !mcfg.enabled {
                continue;
            }
            let wants_reserve = matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea);
            let reserved_rect = compute_reserved_work_area(m, &mcfg, CAPSULE_THICK_DIP);
            let reserved_arr = rect_to_arr(reserved_rect);

            if let Some(existing) = self.instances.iter_mut().find(|i| i.monitor.id == m.id) {
                existing.monitor = m.clone();
                existing.surface.set_topmost(!wants_reserve);
                match plan_work_area_transition(
                    existing.last_work_reserved,
                    existing.last_reserved_rect,
                    wants_reserve,
                    reserved_arr,
                ) {
                    WorkAreaTransition::NoChange => {}
                    WorkAreaTransition::ApplyNow => {
                        pending_apply_ids.push(m.id.clone());
                    }
                    WorkAreaTransition::RestoreAndReapplyAll => {
                        need_work_area_restore = true;
                    }
                }
                continue;
            }

            let init_len = 740.0 + SHADOW_PAD_DIP * 2.0;
            let scfg = surface_cfg(&mcfg);
            let rect = compute_dock_rect(m, &scfg, init_len, SURFACE_THICK_DIP, 0.0);
            let mut surface = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassDockWindow",
                &format!("MiniGlass Dock {}", m.id),
                WindowPlacement {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    topmost: !wants_reserve,
                    click_through: false,
                    no_activate: true,
                },
                m.scale_factor,
                None,
            )?;
            surface.refresh_backdrop_blur(2);
            surface.show();

            if wants_reserve {
                pending_apply_ids.push(m.id.clone());
            }

            self.instances.push(DockMonitorInstance {
                monitor: m.clone(),
                surface,
                hide_spring: SpringValue::with_params(0.0, 260.0, 26.0),
                hover_spring: SpringValue::new(0.0),
                cursor_local: None,
                hits: Vec::new(),
                icon_cache: HashMap::new(),
                hover_weights: HashMap::new(),
                last_work_reserved: wants_reserve,
                last_reserved_rect: if wants_reserve {
                    Some(reserved_arr)
                } else {
                    None
                },
                last_length_dip: init_len,
                last_rect: Some(rect),
            });
        }

        if need_work_area_restore {
            restore_all_work_areas();
            for inst in &mut self.instances {
                let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
                if matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea) {
                    let r = compute_reserved_work_area(&inst.monitor, &mcfg, CAPSULE_THICK_DIP);
                    set_monitor_work_area(r);
                    inst.last_work_reserved = true;
                    inst.last_reserved_rect = Some(rect_to_arr(r));
                } else {
                    inst.last_work_reserved = false;
                    inst.last_reserved_rect = None;
                }
            }
        } else {
            for id in pending_apply_ids {
                if let Some(inst) = self.instances.iter_mut().find(|i| i.monitor.id == id) {
                    let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
                    let r = compute_reserved_work_area(&inst.monitor, &mcfg, CAPSULE_THICK_DIP);
                    set_monitor_work_area(r);
                    inst.last_work_reserved = true;
                    inst.last_reserved_rect = Some(rect_to_arr(r));
                }
            }
        }

        Ok(())
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.instances
            .iter()
            .any(|inst| inst.surface.hwnd.0 as isize == hwnd_raw)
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
        self.instances.iter().any(|inst| inst.hover_spring.target > 0.5)
    }

    pub fn needs_cursor_poll(&self, cfg: &MiniGlassConfig) -> bool {
        self.has_auto_hide(cfg)
            || self.has_active_hover()
            || self.instances.iter().any(|inst| inst.hide_spring.target > 0.5)
    }

    pub fn poll_cursor_state_changed(
        &self,
        cfg: &MiniGlassConfig,
        cursor_screen: Option<[i32; 2]>,
        fullscreen_active: bool,
    ) -> bool {
        if !cfg.dock.enabled {
            return false;
        }
        for inst in &self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            let scfg = surface_cfg(&mcfg);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                SURFACE_THICK_DIP,
                0.0,
            );
            let was_hiding = inst.hide_spring.target > 0.5;
            if matches!(mcfg.visibility, DockVisibilityMode::AutoHide) || fullscreen_active {
                let should_hide = compute_should_hide(
                    &inst.monitor,
                    &mcfg,
                    base_rect,
                    cursor_screen,
                    fullscreen_active,
                    was_hiding,
                );
                if should_hide != was_hiding {
                    return true;
                }
            } else if was_hiding {
                return true;
            }
            if inst.hover_spring.target > 0.5 {
                let inside_dock =
                    cursor_screen.is_some_and(|[cx, cy]| point_in_dock_rect(cx, cy, base_rect));
                if !inside_dock {
                    return true;
                }
            }
        }
        false
    }

    pub fn refresh_running_windows(&mut self) {
        self.running_windows = enumerate_running_windows();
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
        for inst in &mut self.instances {
            if inst.surface.hwnd.0 as isize != hwnd_raw {
                continue;
            }
            if msg == WM_MOUSEWHEEL {
                let delta = (wheel_delta as f32 / 120.0) * 4.0;
                let st = adjust_master_volume(delta);
                out.push(DockEvent::VolumeChanged(st));
                continue;
            }
            let dip_x = x_px as f32 / inst.monitor.scale_factor.max(0.5);
            let dip_y = y_px as f32 / inst.monitor.scale_factor.max(0.5);
            inst.cursor_local = Some([dip_x, dip_y]);
            inst.hover_spring.set_target(1.0);

            if msg == WM_LBUTTONUP {
                for h in &inst.hits {
                    if dip_x >= h.rect[0]
                        && dip_x <= h.rect[0] + h.rect[2]
                        && dip_y >= h.rect[1]
                        && dip_y <= h.rect[1] + h.rect[3]
                    {
                        match &h.kind {
                            HitAction::Launcher => {
                                out.push(DockEvent::OpenLauncher(inst.monitor.id.clone()));
                            }
                            HitAction::PinnedApp { exec, args } => {
                                if exec == "miniglass://settings" {
                                    out.push(DockEvent::OpenSettings);
                                } else {
                                    launch_app(exec, args);
                                }
                            }
                            HitAction::RunningWin { hwnd } => {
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
                            HitAction::VolumeMute => {
                                let st = toggle_master_mute();
                                out.push(DockEvent::VolumeChanged(st));
                            }
                            HitAction::Settings => {
                                out.push(DockEvent::OpenSettings);
                            }
                        }
                        break;
                    }
                }
            } else if msg == WM_MOUSEMOVE {
                inst.hide_spring.set_target(0.0);
            }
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
        dt: f32,
        time_sec: f32,
        cursor_screen: Option<[i32; 2]>,
        fullscreen_active: bool,
    ) -> Result<bool> {
        if !cfg.dock.enabled {
            return Ok(false);
        }

        let mut any_animating = false;
        let audio = get_master_volume();
        let now_str = current_clock_strings(cfg.dock.clock_24h, cfg.dock.clock_show_seconds);

        for inst in &mut self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            let scfg = surface_cfg(&mcfg);
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);

            // Auto-hide cursor edge logic
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                SURFACE_THICK_DIP,
                0.0,
            );
            if matches!(mcfg.visibility, DockVisibilityMode::AutoHide) || fullscreen_active {
                let was_hidden = inst.hide_spring.target > 0.5;
                let should_hide = compute_should_hide(
                    &inst.monitor,
                    &mcfg,
                    base_rect,
                    cursor_screen,
                    fullscreen_active,
                    was_hidden,
                );
                if should_hide {
                    inst.hide_spring.set_target(1.0);
                    inst.cursor_local = None;
                    inst.hover_spring.set_target(0.0);
                } else {
                    inst.hide_spring.set_target(0.0);
                    update_cursor_hover(inst, base_rect, cursor_screen);
                }
            } else {
                inst.hide_spring.set_target(0.0);
                update_cursor_hover(inst, base_rect, cursor_screen);
            }

            if inst.hide_spring.step(dt) {
                any_animating = true;
            }
            if inst.hover_spring.step(dt) {
                any_animating = true;
            }

            // Compute dynamic dock length in DIP (capsule + transparent shadow air)
            let unpinned_running: Vec<&RunningWindow> = if mcfg.show_running_apps {
                self.running_windows
                    .iter()
                    .filter(|w| !cfg.dock.pinned_apps.iter().any(|p| app_matches_window(&p.exec_path, &w.exe_path)))
                    .take(8)
                    .collect()
            } else {
                Vec::new()
            };
            let app_count = cfg.dock.pinned_apps.len() + unpinned_running.len();
            let slot_step = 42.0f32;
            let mut capsule_len = 66.0 + app_count as f32 * slot_step;
            if is_vertical {
                if mcfg.show_quick_controls {
                    capsule_len += 42.0;
                }
                if mcfg.show_alarms_badge && self.active_alarm_label.is_some() {
                    capsule_len += 34.0;
                }
                if mcfg.show_clock {
                    capsule_len += 44.0;
                }
                if mcfg.show_tray_button {
                    capsule_len += 40.0;
                }
                capsule_len = capsule_len.max(210.0);
            } else {
                if mcfg.show_media_controls && media.active {
                    capsule_len += 156.0;
                } else if mcfg.show_media_controls {
                    capsule_len += 82.0;
                }
                if mcfg.show_hardware_stats {
                    capsule_len += 134.0;
                }
                if mcfg.show_quick_controls {
                    capsule_len += 74.0;
                }
                if mcfg.show_alarms_badge && self.active_alarm_label.is_some() {
                    capsule_len += 66.0;
                }
                if mcfg.show_clock {
                    capsule_len += 72.0;
                }
                if mcfg.show_tray_button {
                    capsule_len += 40.0;
                }
                capsule_len = capsule_len.max(250.0);
            }
            let len_dip = capsule_len + SHADOW_PAD_DIP * 2.0;
            inst.last_length_dip = len_dip;

            let rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                len_dip,
                SURFACE_THICK_DIP,
                inst.hide_spring.value,
            );
            if inst.last_rect != Some(rect) {
                let size_changed = inst
                    .last_rect
                    .is_some_and(|prev| prev.width != rect.width || prev.height != rect.height);
                inst.surface.set_bounds(
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    inst.monitor.scale_factor,
                )?;
                if size_changed {
                    inst.surface.refresh_backdrop_blur(2);
                }
                inst.last_rect = Some(rect);
            }

            if matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
                && !inst.last_work_reserved
            {
                let r = compute_reserved_work_area(&inst.monitor, &mcfg, CAPSULE_THICK_DIP);
                set_monitor_work_area(r);
                inst.last_work_reserved = true;
                inst.last_reserved_rect = Some(rect_to_arr(r));
            }

            let sw = inst.surface.width as f32;
            let sh = inst.surface.height as f32;
            let pad_px = SHADOW_PAD_DIP * inst.monitor.scale_factor;
            let cap_w_px = (sw - pad_px * 2.0).max(20.0);
            let cap_h_px = (sh - pad_px * 2.0).max(20.0);
            let cap_radius_px = (cap_w_px.min(cap_h_px) * 0.5)
                .min(tokens.corner_radius * inst.monitor.scale_factor);
            let cursor_px = inst
                .cursor_local
                .map(|[x, y]| [x * inst.monitor.scale_factor, y * inst.monitor.scale_factor])
                .unwrap_or([sw * 0.5, sh * 0.5]);

            let glass = make_glass_uniforms_from_theme(
                tokens,
                accent,
                sw,
                sh,
                [pad_px, pad_px, cap_w_px, cap_h_px],
                cap_radius_px,
                time_sec,
                inst.hover_spring.value,
                cursor_px,
            );

            let dwrite = inst.surface.device.dwrite_factory.clone();
            let d2d_factory = inst.surface.device.d2d_factory.clone();
            let cursor_dip = inst.cursor_local;
            let pinned = &cfg.dock.pinned_apps;
            let running = &self.running_windows;
            let max_mag = cfg.dock.hover_magnification.clamp(1.0, 1.22);
            let hits = &mut inst.hits;
            hits.clear();
            let icon_cache = &mut inst.icon_cache;
            let hover_weights = &mut inst.hover_weights;
            let alarm_lbl = &self.active_alarm_label;

            inst.surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
                let text_pri = tokens.text_primary;
                let text_sec = tokens.text_secondary;
                let pad = SHADOW_PAD_DIP;
                let cap_x = pad;
                let cap_y = pad;
                let cap_w = (dip_w - pad * 2.0).max(20.0);
                let cap_h = (dip_h - pad * 2.0).max(20.0);

                if is_vertical {
                    let center_x = cap_x + cap_w * 0.5;
                    let mut cur = cap_y + 10.0;

                    // 1. Windows 11 Launcher Logo (borderless, soft glow on hover)
                    let orb_rect = [center_x - 18.0, cur, 36.0, 36.0];
                    let h_win = step_hover(hover_weights, "launcher", pt_in_rect(cursor_dip, orb_rect), dt, &mut any_animating);
                    if h_win > 0.01 {
                        draw_glass_pill(
                            ctx,
                            orb_rect,
                            11.0,
                            [accent[0], accent[1], accent[2], 0.16 * h_win],
                            [accent[0], accent[1], accent[2], 0.30 * h_win],
                            0.8,
                        );
                    }
                    draw_win11_logo(ctx, orb_rect, 1.0 + 0.10 * h_win);
                    hits.push(DockHitZone {
                        rect: orb_rect,
                        kind: HitAction::Launcher,
                    });
                    cur += 42.0;

                    // Hairline Horizontal Divider
                    draw_glass_pill(
                        ctx,
                        [cap_x + 12.0, cur, cap_w - 24.0, 1.0],
                        0.5,
                        [1.0, 1.0, 1.0, 0.14],
                        [0.0; 4],
                        0.0,
                    );
                    cur += 8.0;

                    let mut bottom = cap_y + cap_h - 10.0;
                    if mcfg.show_tray_button {
                        bottom -= 32.0;
                        let r = [center_x - 16.0, bottom, 32.0, 32.0];
                        let h = step_hover(hover_weights, "settings", pt_in_rect(cursor_dip, r), dt, &mut any_animating);
                        if h > 0.01 {
                            draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.13 * h], [0.0; 4], 0.0);
                        }
                        draw_gear_icon(ctx, &d2d_factory, r, text_pri);
                        hits.push(DockHitZone {
                            rect: r,
                            kind: HitAction::Settings,
                        });
                        bottom -= 6.0;
                    }
                    if mcfg.show_clock {
                        bottom -= 34.0;
                        let r = [cap_x + 4.0, bottom, cap_w - 8.0, 34.0];
                        draw_text_centered(ctx, &dwrite, &now_str.0, [r[0], r[1], r[2], 18.0], 12.0, 600, text_pri);
                        draw_text_centered(ctx, &dwrite, &now_str.1, [r[0], r[1] + 16.0, r[2], 15.0], 9.0, 400, text_sec);
                        bottom -= 6.0;
                    }
                    if mcfg.show_alarms_badge {
                        if let Some(lbl) = alarm_lbl {
                            bottom -= 26.0;
                            let r = [cap_x + 6.0, bottom, cap_w - 12.0, 26.0];
                            draw_glass_pill(ctx, r, 8.0, [accent[0], accent[1], accent[2], 0.20], [accent[0], accent[1], accent[2], 0.45], 0.8);
                            draw_text_centered(ctx, &dwrite, lbl, r, 9.5, 600, text_pri);
                            bottom -= 6.0;
                        }
                    }
                    if mcfg.show_quick_controls {
                        bottom -= 34.0;
                        let r = [center_x - 18.0, bottom, 36.0, 34.0];
                        let h = step_hover(hover_weights, "volume", pt_in_rect(cursor_dip, r), dt, &mut any_animating);
                        if h > 0.01 {
                            draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.13 * h], [0.0; 4], 0.0);
                        }
                        draw_speaker_icon(ctx, &d2d_factory, [center_x - 10.0, bottom + 2.0, 20.0, 18.0], text_pri, audio.muted);
                        let lbl = if audio.muted {
                            "Mute".to_string()
                        } else {
                            format!("{}%", audio.volume_percent.round() as i32)
                        };
                        draw_text_centered(ctx, &dwrite, &lbl, [r[0], bottom + 18.0, r[2], 14.0], 9.0, 500, text_sec);
                        hits.push(DockHitZone {
                            rect: r,
                            kind: HitAction::VolumeMute,
                        });
                        bottom -= 6.0;
                    }

                    // Pinned Apps vertically (borderless, smooth hover)
                    for app in pinned {
                        if cur + 42.0 > bottom {
                            break;
                        }
                        let slot = [cap_x + 4.0, cur, cap_w - 8.0, 40.0];
                        let h_t = step_hover(hover_weights, &format!("pin:{}", app.exec_path), pt_in_rect(cursor_dip, slot), dt, &mut any_animating);
                        let scale_t = 1.0 + (max_mag - 1.0) * h_t;
                        let sz = 30.0 * scale_t;
                        let r = [center_x - sz * 0.5 - 1.5 * h_t, cur + (40.0 - sz) * 0.5, sz, sz];
                        let matched_win = running.iter().find(|w| app_matches_window(&app.exec_path, &w.exe_path));

                        if h_t > 0.01 {
                            draw_glass_pill(ctx, [center_x - 18.0, cur + 2.0, 36.0, 36.0], 11.0, [1.0, 1.0, 1.0, 0.14 * h_t], [0.0; 4], 0.0);
                        }
                        if !icon_cache.contains_key(&app.exec_path) {
                            if app.exec_path == "miniglass://settings" {
                                if let Some(bmp) = create_bitmap_from_ico_bytes(ctx, MINIGLASS_ICO, 48) {
                                    icon_cache.insert(app.exec_path.clone(), bmp);
                                }
                            } else {
                                let win_hwnd = matched_win.map(|w| w.hwnd_raw).unwrap_or(0);
                                let win_exe = matched_win.map(|w| w.exe_path.as_str()).unwrap_or(&app.exec_path);
                                if let Some(ext) = extract_window_hicon(win_hwnd, win_exe) {
                                    if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                        icon_cache.insert(app.exec_path.clone(), bmp);
                                    }
                                }
                            }
                        }
                        if let Some(bmp) = icon_cache.get(&app.exec_path) {
                            unsafe {
                                ctx.DrawBitmap(
                                    bmp,
                                    Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                        left: r[0],
                                        top: r[1],
                                        right: r[0] + sz,
                                        bottom: r[1] + sz,
                                    }),
                                    1.0,
                                    windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                    None,
                                    None,
                                );
                            }
                        } else if app.exec_path.eq_ignore_ascii_case("wt.exe") {
                            draw_terminal_vector_icon(ctx, &d2d_factory, r, accent);
                        } else {
                            let initial = app.name.chars().next().unwrap_or('A').to_string();
                            draw_glass_pill(ctx, r, 9.0, [1.0, 1.0, 1.0, 0.12], [0.0; 4], 0.0);
                            draw_text_centered(ctx, &dwrite, &initial, r, 13.5, 600, text_pri);
                        }
                        if let Some(mw) = matched_win {
                            draw_glass_pill(
                                ctx,
                                [cap_x + cap_w - 5.0, cur + 16.0, 2.5, 8.0],
                                1.2,
                                if mw.is_foreground { accent } else { [text_sec[0], text_sec[1], text_sec[2], 0.75] },
                                [0.0; 4],
                                0.0,
                            );
                        }
                        hits.push(DockHitZone {
                            rect: slot,
                            kind: HitAction::PinnedApp {
                                exec: app.exec_path.clone(),
                                args: app.args.clone(),
                            },
                        });
                        cur += slot_step;
                    }

                    // Running Apps vertically
                    if mcfg.show_running_apps {
                        for w in &unpinned_running {
                            if cur + 42.0 > bottom {
                                break;
                            }
                            let slot = [cap_x + 4.0, cur, cap_w - 8.0, 40.0];
                            let cache_key = format!("hwnd:{}", w.hwnd_raw);
                            let h_t = step_hover(hover_weights, &cache_key, pt_in_rect(cursor_dip, slot), dt, &mut any_animating);
                            let scale_t = 1.0 + (max_mag - 1.0) * h_t;
                            let sz = 29.0 * scale_t;
                            let r = [center_x - sz * 0.5 - 1.5 * h_t, cur + (40.0 - sz) * 0.5, sz, sz];
                            if h_t > 0.01 {
                                draw_glass_pill(ctx, [center_x - 18.0, cur + 2.0, 36.0, 36.0], 11.0, [1.0, 1.0, 1.0, 0.14 * h_t], [0.0; 4], 0.0);
                            }
                            if !icon_cache.contains_key(&cache_key) {
                                if let Some(ext) = extract_window_hicon(w.hwnd_raw, &w.exe_path) {
                                    if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                        icon_cache.insert(cache_key.clone(), bmp);
                                    }
                                }
                            }
                            if let Some(bmp) = icon_cache.get(&cache_key) {
                                unsafe {
                                    ctx.DrawBitmap(
                                        bmp,
                                        Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                            left: r[0],
                                            top: r[1],
                                            right: r[0] + sz,
                                            bottom: r[1] + sz,
                                        }),
                                        1.0,
                                        windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                        None,
                                        None,
                                    );
                                }
                            } else {
                                let initial = w.title.chars().next().unwrap_or('W').to_string();
                                draw_glass_pill(ctx, r, 9.0, [1.0, 1.0, 1.0, 0.12], [0.0; 4], 0.0);
                                draw_text_centered(ctx, &dwrite, &initial, r, 13.0, 600, text_pri);
                            }
                            draw_glass_pill(
                                ctx,
                                [cap_x + cap_w - 5.0, cur + 16.0, 2.5, 8.0],
                                1.2,
                                if w.is_foreground { accent } else { [text_sec[0], text_sec[1], text_sec[2], 0.70] },
                                [0.0; 4],
                                0.0,
                            );
                            hits.push(DockHitZone {
                                rect: slot,
                                kind: HitAction::RunningWin { hwnd: w.hwnd_raw },
                            });
                            cur += slot_step;
                        }
                    }
                    return;
                }

                // === HORIZONTAL HALOBAR-INSPIRED DOCK ===
                let mut cur = cap_x + 12.0;
                let center_y = cap_y + cap_h * 0.5;

                // 1. Windows 11 Launcher Button (borderless, soft accent pill on hover)
                let orb_rect = [cur, center_y - 18.0, 36.0, 36.0];
                let h_win = step_hover(hover_weights, "launcher", pt_in_rect(cursor_dip, orb_rect), dt, &mut any_animating);
                if h_win > 0.01 {
                    draw_glass_pill(
                        ctx,
                        orb_rect,
                        11.0,
                        [accent[0], accent[1], accent[2], 0.16 * h_win],
                        [accent[0], accent[1], accent[2], 0.32 * h_win],
                        0.8,
                    );
                }
                draw_win11_logo(ctx, orb_rect, 1.0 + 0.10 * h_win);
                hits.push(DockHitZone {
                    rect: orb_rect,
                    kind: HitAction::Launcher,
                });
                cur += 44.0;

                // Hairline Divider
                draw_glass_pill(
                    ctx,
                    [cur, center_y - 10.0, 1.0, 20.0],
                    0.5,
                    [1.0, 1.0, 1.0, 0.14],
                    [0.0; 4],
                    0.0,
                );
                cur += 8.0;

                // 2. Pinned Apps (borderless floating icons + smooth non-colliding hover)
                for app in pinned {
                    let slot = [cur, cap_y + 4.0, slot_step - 2.0, cap_h - 8.0];
                    let h_t = step_hover(hover_weights, &format!("pin:{}", app.exec_path), pt_in_rect(cursor_dip, slot), dt, &mut any_animating);
                    let scale_t = 1.0 + (max_mag - 1.0) * h_t;
                    let sz = 30.0 * scale_t;
                    let slot_cx = cur + (slot_step - 2.0) * 0.5;
                    let r = [slot_cx - sz * 0.5, center_y - sz * 0.5 - 2.0 * h_t, sz, sz];
                    let matched_win = running.iter().find(|w| app_matches_window(&app.exec_path, &w.exe_path));

                    if h_t > 0.01 {
                        draw_glass_pill(
                            ctx,
                            [slot_cx - 18.0, center_y - 18.0, 36.0, 36.0],
                            11.0,
                            [1.0, 1.0, 1.0, 0.14 * h_t],
                            [0.0; 4],
                            0.0,
                        );
                    }
                    if !icon_cache.contains_key(&app.exec_path) {
                        if app.exec_path == "miniglass://settings" {
                            if let Some(bmp) = create_bitmap_from_ico_bytes(ctx, MINIGLASS_ICO, 48) {
                                icon_cache.insert(app.exec_path.clone(), bmp);
                            }
                        } else {
                            let win_hwnd = matched_win.map(|w| w.hwnd_raw).unwrap_or(0);
                            let win_exe = matched_win.map(|w| w.exe_path.as_str()).unwrap_or(&app.exec_path);
                            if let Some(ext) = extract_window_hicon(win_hwnd, win_exe) {
                                if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                    icon_cache.insert(app.exec_path.clone(), bmp);
                                }
                            }
                        }
                    }
                    if let Some(bmp) = icon_cache.get(&app.exec_path) {
                        unsafe {
                            ctx.DrawBitmap(
                                bmp,
                                Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                    left: r[0],
                                    top: r[1],
                                    right: r[0] + sz,
                                    bottom: r[1] + sz,
                                }),
                                1.0,
                                windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                None,
                                None,
                            );
                        }
                    } else if app.exec_path.eq_ignore_ascii_case("wt.exe") {
                        draw_terminal_vector_icon(ctx, &d2d_factory, r, accent);
                    } else {
                        let initial = app.name.chars().next().unwrap_or('A').to_string();
                        draw_glass_pill(ctx, r, 9.0, [1.0, 1.0, 1.0, 0.12], [0.0; 4], 0.0);
                        draw_text_centered(ctx, &dwrite, &initial, r, 13.5, 600, text_pri);
                    }
                    if let Some(mw) = matched_win {
                        let dot_w = if mw.is_foreground { 10.0 } else { 5.0 };
                        draw_glass_pill(
                            ctx,
                            [slot_cx - dot_w * 0.5, cap_y + cap_h - 5.5, dot_w, 2.5],
                            1.25,
                            if mw.is_foreground { accent } else { [text_sec[0], text_sec[1], text_sec[2], 0.72] },
                            [0.0; 4],
                            0.0,
                        );
                    }
                    hits.push(DockHitZone {
                        rect: slot,
                        kind: HitAction::PinnedApp {
                            exec: app.exec_path.clone(),
                            args: app.args.clone(),
                        },
                    });
                    cur += slot_step;
                }

                // 3. Running non-pinned windows
                if mcfg.show_running_apps {
                    for w in &unpinned_running {
                        if cur + slot_step > cap_x + cap_w - 340.0 {
                            break;
                        }
                        let slot = [cur, cap_y + 4.0, slot_step - 2.0, cap_h - 8.0];
                        let cache_key = format!("hwnd:{}", w.hwnd_raw);
                        let h_t = step_hover(hover_weights, &cache_key, pt_in_rect(cursor_dip, slot), dt, &mut any_animating);
                        let scale_t = 1.0 + (max_mag - 1.0) * h_t;
                        let sz = 29.0 * scale_t;
                        let slot_cx = cur + (slot_step - 2.0) * 0.5;
                        let r = [slot_cx - sz * 0.5, center_y - sz * 0.5 - 2.0 * h_t, sz, sz];
                        if h_t > 0.01 {
                            draw_glass_pill(
                                ctx,
                                [slot_cx - 18.0, center_y - 18.0, 36.0, 36.0],
                                11.0,
                                [1.0, 1.0, 1.0, 0.14 * h_t],
                                [0.0; 4],
                                0.0,
                            );
                        }
                        if !icon_cache.contains_key(&cache_key) {
                            if let Some(ext) = extract_window_hicon(w.hwnd_raw, &w.exe_path) {
                                if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                    icon_cache.insert(cache_key.clone(), bmp);
                                }
                            }
                        }
                        if let Some(bmp) = icon_cache.get(&cache_key) {
                            unsafe {
                                ctx.DrawBitmap(
                                    bmp,
                                    Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                        left: r[0],
                                        top: r[1],
                                        right: r[0] + sz,
                                        bottom: r[1] + sz,
                                    }),
                                    1.0,
                                    windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                    None,
                                    None,
                                );
                            }
                        } else {
                            let initial = w.title.chars().next().unwrap_or('W').to_string();
                            draw_glass_pill(ctx, r, 9.0, [1.0, 1.0, 1.0, 0.12], [0.0; 4], 0.0);
                            draw_text_centered(ctx, &dwrite, &initial, r, 13.0, 600, text_pri);
                        }

                        let dot_w = if w.is_foreground { 10.0 } else { 5.0 };
                        draw_glass_pill(
                            ctx,
                            [slot_cx - dot_w * 0.5, cap_y + cap_h - 5.5, dot_w, 2.5],
                            1.25,
                            if w.is_foreground { accent } else { [text_sec[0], text_sec[1], text_sec[2], 0.72] },
                            [0.0; 4],
                            0.0,
                        );
                        hits.push(DockHitZone {
                            rect: slot,
                            kind: HitAction::RunningWin { hwnd: w.hwnd_raw },
                        });
                        cur += slot_step;
                    }
                }

                // === RIGHT HALOBAR UTILITY CLUSTER (Hairline dividers, zero clunky boxes) ===
                let mut right = cap_x + cap_w - 12.0;

                // Settings / Tray button (vector gear, borderless until hovered)
                if mcfg.show_tray_button {
                    right -= 32.0;
                    let r = [right, center_y - 16.0, 32.0, 32.0];
                    let h = step_hover(hover_weights, "settings", pt_in_rect(cursor_dip, r), dt, &mut any_animating);
                    if h > 0.01 {
                        draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.13 * h], [0.0; 4], 0.0);
                    }
                    draw_gear_icon(ctx, &d2d_factory, r, text_pri);
                    hits.push(DockHitZone {
                        rect: r,
                        kind: HitAction::Settings,
                    });
                    right -= 8.0;
                }

                // Clock / Date
                if mcfg.show_clock {
                    right -= 62.0;
                    let r = [right, center_y - 17.0, 62.0, 34.0];
                    draw_text_centered(ctx, &dwrite, &now_str.0, [r[0], r[1], r[2], 19.0], 13.5, 600, text_pri);
                    draw_text_centered(ctx, &dwrite, &now_str.1, [r[0], r[1] + 17.0, r[2], 15.0], 9.5, 400, text_sec);
                    right -= 8.0;
                    draw_glass_pill(ctx, [right, center_y - 10.0, 1.0, 20.0], 0.5, [1.0, 1.0, 1.0, 0.14], [0.0; 4], 0.0);
                    right -= 8.0;
                }

                // Alarms badge
                if mcfg.show_alarms_badge {
                    if let Some(lbl) = alarm_lbl {
                        right -= 56.0;
                        let r = [right, center_y - 13.0, 56.0, 26.0];
                        draw_glass_pill(ctx, r, 13.0, [accent[0], accent[1], accent[2], 0.18], [accent[0], accent[1], accent[2], 0.40], 0.8);
                        draw_text_centered(ctx, &dwrite, lbl, r, 10.5, 600, text_pri);
                        right -= 8.0;
                    }
                }

                // Quick Volume Control (vector speaker + %; hover glow only on hover)
                if mcfg.show_quick_controls {
                    right -= 60.0;
                    let r = [right, center_y - 15.0, 60.0, 30.0];
                    let h = step_hover(hover_weights, "volume", pt_in_rect(cursor_dip, r), dt, &mut any_animating);
                    if h > 0.01 {
                        draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.13 * h], [0.0; 4], 0.0);
                    }
                    draw_speaker_icon(ctx, &d2d_factory, [r[0] + 6.0, r[1] + 5.0, 18.0, 20.0], text_pri, audio.muted);
                    let lbl = if audio.muted {
                        "Mute".to_string()
                    } else {
                        format!("{}%", audio.volume_percent.round() as i32)
                    };
                    draw_text(
                        ctx,
                        &dwrite,
                        &lbl,
                        [r[0] + 25.0, r[1] + 7.5, 32.0, 16.0],
                        10.5,
                        500,
                        text_pri,
                        false,
                        false,
                    );
                    hits.push(DockHitZone {
                        rect: r,
                        kind: HitAction::VolumeMute,
                    });
                    right -= 8.0;
                    draw_glass_pill(ctx, [right, center_y - 10.0, 1.0, 20.0], 0.5, [1.0, 1.0, 1.0, 0.14], [0.0; 4], 0.0);
                    right -= 8.0;
                }

                // Compact Hardware Stats (clean colored dots + tabular text, zero heavy box)
                if mcfg.show_hardware_stats && !is_vertical && right - cur > 160.0 {
                    right -= 126.0;
                    let r = [right, center_y - 15.0, 126.0, 30.0];
                    draw_glass_pill(ctx, [r[0] + 4.0, center_y - 3.0, 6.0, 6.0], 3.0, accent, [0.0; 4], 0.0);
                    let cpu_txt = format!("CPU {:>2.0}%", hw.cpu_percent);
                    draw_text(ctx, &dwrite, &cpu_txt, [r[0] + 14.0, r[1] + 7.5, 52.0, 16.0], 10.5, 500, text_pri, false, false);

                    let (dot_col, gpu_txt) = match (hw.gpu_percent, hw.gpu_temp_c) {
                        (_, Some(t)) => {
                            let c = if t >= 78 {
                                [0.98, 0.45, 0.42, 0.95]
                            } else {
                                [0.35, 0.88, 0.65, 0.95]
                            };
                            (c, format!("GPU {t}°"))
                        }
                        _ => ([0.52, 0.80, 0.98, 0.92], format!("RAM {:.0}%", hw.ram_percent)),
                    };
                    draw_glass_pill(ctx, [r[0] + 68.0, center_y - 3.0, 6.0, 6.0], 3.0, dot_col, [0.0; 4], 0.0);
                    draw_text(ctx, &dwrite, &gpu_txt, [r[0] + 78.0, r[1] + 7.5, 50.0, 16.0], 10.5, 500, text_pri, false, false);
                    right -= 8.0;
                    draw_glass_pill(ctx, [right, center_y - 10.0, 1.0, 20.0], 0.5, [1.0, 1.0, 1.0, 0.14], [0.0; 4], 0.0);
                    right -= 8.0;
                }

                // SMTC Media Mini-Controls (HaloBar style: vector glyphs, compact title only if active)
                if mcfg.show_media_controls && !is_vertical && right - cur > 100.0 {
                    let block_w = if media.active && !media.title.is_empty() { 148.0 } else { 76.0 };
                    right -= block_w;
                    let r = [right, center_y - 15.0, block_w, 30.0];
                    let ctrl_x = if media.active && !media.title.is_empty() {
                        draw_glass_pill(
                            ctx,
                            [r[0] + 4.0, center_y - 3.0, 6.0, 6.0],
                            3.0,
                            if media.is_playing { accent } else { text_sec },
                            [0.0; 4],
                            0.0,
                        );
                        let title = truncate_str(&media.title, 11);
                        draw_text(
                            ctx,
                            &dwrite,
                            &title,
                            [r[0] + 14.0, r[1] + 7.5, 62.0, 16.0],
                            10.5,
                            500,
                            text_pri,
                            false,
                            false,
                        );
                        r[0] + 78.0
                    } else {
                        r[0] + 2.0
                    };
                    let prev_r = [ctrl_x, r[1] + 2.0, 22.0, 26.0];
                    let play_r = [ctrl_x + 23.0, r[1] + 2.0, 24.0, 26.0];
                    let next_r = [ctrl_x + 48.0, r[1] + 2.0, 22.0, 26.0];

                    let hp = step_hover(hover_weights, "m_prev", pt_in_rect(cursor_dip, prev_r), dt, &mut any_animating);
                    let hl = step_hover(hover_weights, "m_play", pt_in_rect(cursor_dip, play_r), dt, &mut any_animating);
                    let hn = step_hover(hover_weights, "m_next", pt_in_rect(cursor_dip, next_r), dt, &mut any_animating);
                    if hp > 0.01 {
                        draw_glass_pill(ctx, prev_r, 8.0, [1.0, 1.0, 1.0, 0.12 * hp], [0.0; 4], 0.0);
                    }
                    if hl > 0.01 {
                        draw_glass_pill(ctx, play_r, 8.0, [accent[0], accent[1], accent[2], 0.18 * hl], [0.0; 4], 0.0);
                    }
                    if hn > 0.01 {
                        draw_glass_pill(ctx, next_r, 8.0, [1.0, 1.0, 1.0, 0.12 * hn], [0.0; 4], 0.0);
                    }

                    draw_media_glyph(ctx, &d2d_factory, prev_r, MediaGlyph::Prev, text_sec);
                    draw_media_glyph(
                        ctx,
                        &d2d_factory,
                        play_r,
                        if media.is_playing { MediaGlyph::Pause } else { MediaGlyph::Play },
                        if media.is_playing { accent } else { text_pri },
                    );
                    draw_media_glyph(ctx, &d2d_factory, next_r, MediaGlyph::Next, text_sec);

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
            })?;
        }

        Ok(any_animating)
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
    use miniglass_core::DockMonitorConfig;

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
    fn work_area_transition_handles_all_cases() {
        let r1 = [0, 0, 2560, 1346];
        let r2 = [0, 94, 2560, 1440];

        assert_eq!(
            plan_work_area_transition(false, None, false, r1),
            WorkAreaTransition::NoChange
        );
        assert_eq!(
            plan_work_area_transition(false, None, true, r1),
            WorkAreaTransition::ApplyNow
        );
        assert_eq!(
            plan_work_area_transition(true, Some(r1), false, r1),
            WorkAreaTransition::RestoreAndReapplyAll
        );
        assert_eq!(
            plan_work_area_transition(true, Some(r1), true, r1),
            WorkAreaTransition::NoChange
        );
        assert_eq!(
            plan_work_area_transition(true, Some(r1), true, r2),
            WorkAreaTransition::RestoreAndReapplyAll
        );
    }

    #[test]
    fn auto_hide_reveals_at_edges_and_inside_dock_and_hides_in_fullscreen() {
        let mon = sample_monitor();
        let mut cfg = DockMonitorConfig {
            visibility: DockVisibilityMode::AutoHide,
            ..Default::default()
        };
        let base_rect = compute_dock_rect(&mon, &cfg, 760.0, 66.0, 0.0);

        // Center of screen -> hidden
        assert!(compute_should_hide(&mon, &cfg, base_rect, Some([1280, 720]), false, true));
        // Inside invisible dock rect while hidden (above 18px edge) -> stays hidden
        assert!(compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([base_rect.x + 100, base_rect.y + 10]),
            false,
            true
        ));
        // Bottom edge while hidden -> reveals
        assert!(!compute_should_hide(&mon, &cfg, base_rect, Some([1280, 1435]), false, true));
        // Inside revealed dock rect (above 18px edge) -> stays revealed
        assert!(!compute_should_hide(
            &mon,
            &cfg,
            base_rect,
            Some([base_rect.x + 100, base_rect.y + 10]),
            false,
            false
        ));
        // Fullscreen active -> always hidden even at edge
        assert!(compute_should_hide(&mon, &cfg, base_rect, Some([1280, 1435]), true, false));
        // Cursor on another monitor -> hidden
        assert!(compute_should_hide(&mon, &cfg, base_rect, Some([-100, 1435]), false, false));
        // Cursor unavailable -> hidden
        assert!(compute_should_hide(&mon, &cfg, base_rect, None, false, false));

        // Left edge dock
        cfg.position = DockPosition::Left;
        let left_rect = compute_dock_rect(&mon, &cfg, 500.0, 66.0, 0.0);
        assert!(!compute_should_hide(&mon, &cfg, left_rect, Some([4, 700]), false, true));
        assert!(compute_should_hide(&mon, &cfg, left_rect, Some([400, 700]), false, false));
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

        // Initial render with cursor in center -> dock hides
        let _ = dock
            .update_and_render(&cfg, &tokens, [0.4, 0.7, 1.0, 1.0], &hw, &media, 0.016, 0.1, Some([1280, 720]), false)
            .expect("render");
        assert!(dock.instances[0].hide_spring.target > 0.5);

        // Moving cursor over invisible dock area while hidden must NOT pop it up
        let base_rect = compute_dock_rect(
            &mon,
            &surface_cfg(&cfg.dock.config_for_monitor(&mon.id)),
            dock.instances[0].last_length_dip,
            SURFACE_THICK_DIP,
            0.0,
        );
        assert!(!dock.poll_cursor_state_changed(
            &cfg,
            Some([base_rect.x + 80, base_rect.y + 10]),
            false
        ));

        // Moving cursor to bottom edge wakes up immediately
        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 1435]), false));
        let _ = dock
            .update_and_render(&cfg, &tokens, [0.4, 0.7, 1.0, 1.0], &hw, &media, 0.016, 0.2, Some([1280, 1435]), false)
            .expect("reveal");
        assert!(dock.instances[0].hide_spring.target < 0.5);

        // Simulate hover inside dock via WM_MOUSEMOVE, then move cursor along edge outside dock
        let hwnd_raw = dock.instances[0].surface.hwnd.0 as isize;
        let _ = dock.handle_mouse_input(hwnd_raw, WM_MOUSEMOVE, 120, 30, 0);
        assert!(dock.has_active_hover());

        // Cursor moves to bottom-left corner (still near edge, outside dock rect) -> poll detects hover exit
        assert!(dock.poll_cursor_state_changed(&cfg, Some([10, 1435]), false));
        let _ = dock
            .update_and_render(&cfg, &tokens, [0.4, 0.7, 1.0, 1.0], &hw, &media, 0.016, 0.3, Some([10, 1435]), false)
            .expect("clear hover at edge");
        assert!(!dock.has_active_hover());
        // Subsequent idle poll at same position must be false (no infinite redraw loop!)
        assert!(!dock.poll_cursor_state_changed(&cfg, Some([10, 1435]), false));

        // Fullscreen enter & exit in AlwaysOnTop mode
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AlwaysOnTop;
        dock.sync_monitors(&cfg, std::slice::from_ref(&mon))
            .expect("sync always-on-top");
        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 720]), true));
        let _ = dock
            .update_and_render(&cfg, &tokens, [0.4, 0.7, 1.0, 1.0], &hw, &media, 0.016, 0.4, Some([1280, 720]), true)
            .expect("hide in fullscreen");
        assert!(dock.instances[0].hide_spring.target > 0.5);
        // Exiting fullscreen immediately signals redraw
        assert!(dock.poll_cursor_state_changed(&cfg, Some([1280, 720]), false));
    }
}
