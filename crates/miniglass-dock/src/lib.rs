pub mod layout;
pub mod windows_enum;

use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};

use miniglass_core::{
    adjust_master_volume, apply_monitor_work_areas_async, get_master_volume,
    restore_all_work_areas, send_media_action, toggle_master_mute, AudioStatus, DockPosition,
    DockVisibilityMode, HardwareSnapshot, MediaAction, MediaSnapshot, MiniGlassConfig, MonitorInfo,
    ThemeTokens,
};
use miniglass_render::d2d_helpers::{create_text_format, d2d_color, draw_app_icon_fallback};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    create_bitmap_from_hicon, draw_gear_icon, draw_glass_pill, draw_hairline_h, draw_hairline_v,
    draw_media_glyph, draw_speaker_icon, draw_text_centered, draw_timer_icon, draw_win11_logo,
    hairline_color, render_offscreen_glass_bgra, surface_fill, CompositionSurface, GlassUniforms,
    MediaGlyph, RenderDevice, SpringValue, WindowPlacement,
};

use crate::layout::{
    compute_dock_rect, compute_reserved_work_area, hover_magnification_factor, DockRect,
};
use crate::windows_enum::{
    activate_or_toggle_window, app_matches_window, enumerate_running_windows, extract_window_hicon,
    launch_app, RunningWindow,
};

const SHADOW_PAD_DIP: f32 = 10.0;
const CAPSULE_THICK_DIP_H: f32 = 52.0;
const CAPSULE_THICK_DIP_V: f32 = 54.0;
const AUTO_HIDE_LEAVE_DELAY_MS: u64 = 260;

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
    OpenContextMenu,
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
    PinnedApp {
        exec: String,
        args: String,
        running_hwnd: Option<isize>,
    },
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
    pos_x_spring: SpringValue,
    pos_y_spring: SpringValue,
    width_spring: SpringValue,
    height_spring: SpringValue,
    needs_backdrop_refresh: bool,
    leave_started_at: Option<Instant>,
    revealed_by_cursor: bool,
    cursor_local: Option<[f32; 2]>,
    hits: Vec<DockHitZone>,
    icon_cache: HashMap<String, ID2D1Bitmap1>,
    hover_weights: HashMap<String, f32>,
    last_length_dip: f32,
    last_rect: Option<DockRect>,
    was_fullscreen_topmost: bool,
}

fn rect_to_arr(r: windows::Win32::Foundation::RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

fn compute_desired_work_area(
    monitor: &MonitorInfo,
    cfg: &MiniGlassConfig,
    mcfg: &miniglass_core::DockMonitorConfig,
) -> Option<windows::Win32::Foundation::RECT> {
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    if cfg.dock.enabled && mcfg.enabled && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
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
    audio: AudioStatus,
    last_applied_work_area: HashMap<String, [i32; 4]>,
    any_work_reserved: bool,
    pub active_alarm_label: Option<String>,
}

impl Drop for DockController {
    fn drop(&mut self) {
        if self.any_work_reserved {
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
            audio: get_master_volume(),
            last_applied_work_area: HashMap::new(),
            any_work_reserved: false,
            active_alarm_label: None,
        }
    }

    pub fn refresh_audio(&mut self) {
        self.audio = get_master_volume();
    }

    pub fn sync_monitors(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<bool> {
        self.last_applied_work_area
            .retain(|id, _| monitors.iter().any(|m| &m.id == id));

        let mut changed_rects = Vec::new();
        let mut any_reserved_now = false;
        for m in monitors {
            let mcfg = cfg.dock.config_for_monitor(&m.id);
            if cfg.dock.enabled
                && mcfg.enabled
                && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
            {
                any_reserved_now = true;
            }
            if let Some(desired) = compute_desired_work_area(m, cfg, &mcfg) {
                let desired_arr = rect_to_arr(desired);
                let current_arr = [m.work_x, m.work_y, m.work_x + m.work_width, m.work_y + m.work_height];
                let cached = self.last_applied_work_area.get(&m.id).copied();
                if cached != Some(desired_arr) && current_arr != desired_arr {
                    changed_rects.push(desired);
                }
                self.last_applied_work_area.insert(m.id.clone(), desired_arr);
            } else {
                self.last_applied_work_area.remove(&m.id);
            }
        }
        self.any_work_reserved = any_reserved_now;

        if !cfg.dock.enabled {
            self.instances.clear();
            let changed = !changed_rects.is_empty();
            if changed {
                apply_monitor_work_areas_async(changed_rects, cfg.taskbar.hide_native);
            }
            return Ok(changed);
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
                if !existing.was_fullscreen_topmost {
                    existing.surface.set_topmost(true);
                }
                continue;
            }

            let init_len = 740.0 + SHADOW_PAD_DIP * 2.0;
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
            surface.refresh_backdrop_blur(2);
            surface.show();

            self.instances.push(DockMonitorInstance {
                monitor: m.clone(),
                surface,
                hide_spring: SpringValue::with_params(0.0, 260.0, 26.0),
                hover_spring: SpringValue::new(0.0),
                pos_x_spring: SpringValue::with_params(rect.x as f32, 280.0, 30.0),
                pos_y_spring: SpringValue::with_params(rect.y as f32, 280.0, 30.0),
                width_spring: SpringValue::with_params(rect.width as f32, 280.0, 30.0),
                height_spring: SpringValue::with_params(rect.height as f32, 280.0, 30.0),
                needs_backdrop_refresh: false,
                leave_started_at: None,
                revealed_by_cursor: false,
                cursor_local: None,
                hits: Vec::new(),
                icon_cache: HashMap::new(),
                hover_weights: HashMap::new(),
                last_length_dip: init_len,
                last_rect: Some(rect),
                was_fullscreen_topmost: false,
            });
        }

        let changed_work_area = !changed_rects.is_empty();
        if changed_work_area {
            apply_monitor_work_areas_async(changed_rects, cfg.taskbar.hide_native);
        }

        Ok(changed_work_area)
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
            || self
                .instances
                .iter()
                .any(|inst| inst.hide_spring.target > 0.5 || inst.leave_started_at.is_some())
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
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surface_thick_dip(is_vertical),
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
                if fullscreen_active || !inst.revealed_by_cursor {
                    if should_hide != was_hiding {
                        return true;
                    }
                } else if should_hide != was_hiding {
                    if !should_hide {
                        return true;
                    }
                    if inst
                        .leave_started_at
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(AUTO_HIDE_LEAVE_DELAY_MS))
                    {
                        return true;
                    }
                } else if inst.leave_started_at.is_some() && !should_hide {
                    return true;
                }
            } else if was_hiding || inst.leave_started_at.is_some() {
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
                self.audio = st;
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
                            HitAction::PinnedApp {
                                exec,
                                args,
                                running_hwnd,
                            } => {
                                if exec == "miniglass://settings" {
                                    out.push(DockEvent::OpenSettings);
                                } else if let Some(hwnd) = running_hwnd {
                                    activate_or_toggle_window(*hwnd);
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
                                self.audio = st;
                                out.push(DockEvent::VolumeChanged(st));
                            }
                            HitAction::Settings => {
                                out.push(DockEvent::OpenSettings);
                            }
                        }
                        break;
                    }
                }
            } else if msg == WM_RBUTTONUP {
                out.push(DockEvent::OpenContextMenu);
            } else if msg == WM_MOUSEMOVE {
                inst.hide_spring.set_target(0.0);
                inst.leave_started_at = None;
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
        let audio = self.audio;
        let now_str = current_clock_strings(cfg.dock.clock_24h, cfg.dock.clock_show_seconds);

        for inst in &mut self.instances {
            let mcfg = cfg.dock.config_for_monitor(&inst.monitor.id);
            let scfg = surface_cfg(&mcfg);
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
            let surf_thick = surface_thick_dip(is_vertical);

            // Auto-hide cursor edge logic with subtle leave grace delay
            let base_rect = compute_dock_rect(
                &inst.monitor,
                &scfg,
                inst.last_length_dip,
                surf_thick,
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
                if fullscreen_active {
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
                    inst.leave_started_at = None;
                    inst.revealed_by_cursor = true;
                    inst.hide_spring.set_target(0.0);
                    update_cursor_hover(inst, base_rect, cursor_screen);
                }
            } else {
                inst.leave_started_at = None;
                inst.revealed_by_cursor = false;
                inst.hide_spring.set_target(0.0);
                update_cursor_hover(inst, base_rect, cursor_screen);
            }

            if fullscreen_active != inst.was_fullscreen_topmost {
                inst.was_fullscreen_topmost = fullscreen_active;
                inst.surface.set_topmost(!fullscreen_active);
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
                    .filter(|w| !cfg.dock.pinned_apps.iter().any(|p| app_matches_window(p, &w.exe_path)))
                    .take(8)
                    .collect()
            } else {
                Vec::new()
            };
            let len_dip = compute_dock_length_dip(
                cfg,
                &mcfg,
                unpinned_running.len(),
                media,
                self.active_alarm_label.as_deref(),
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
            bounds_animating |= inst.pos_x_spring.step(dt);
            bounds_animating |= inst.pos_y_spring.step(dt);
            bounds_animating |= inst.width_spring.step(dt);
            bounds_animating |= inst.height_spring.step(dt);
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
                inst.needs_backdrop_refresh = true;
                inst.last_rect = Some(rect);
            } else if !bounds_animating && inst.needs_backdrop_refresh && inst.hide_spring.value < 0.05 {
                inst.surface.refresh_backdrop_blur(2);
                inst.needs_backdrop_refresh = false;
            }

            let sw = inst.surface.width as f32;
            let sh = inst.surface.height as f32;
            let glass = make_dock_glass_uniform(
                tokens,
                accent,
                sw,
                sh,
                inst.monitor.scale_factor,
                time_sec,
                inst.hover_spring.value,
                inst.cursor_local,
            );

            let dwrite = inst.surface.device.dwrite_factory.clone();
            let d2d_factory = inst.surface.device.d2d_factory.clone();
            let cursor_dip = inst.cursor_local;
            let pinned = &cfg.dock.pinned_apps;
            let all_running = &self.running_windows;
            let max_mag = cfg.dock.hover_magnification.clamp(1.0, 1.22);
            let hits = &mut inst.hits;
            hits.clear();
            let icon_cache = &mut inst.icon_cache;
            let hover_weights = &mut inst.hover_weights;
            let alarm_lbl = self.active_alarm_label.as_deref();

            inst.surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
                draw_dock_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    mcfg.position,
                    &mcfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    &audio,
                    &now_str,
                    pinned,
                    all_running,
                    &unpinned_running,
                    alarm_lbl,
                    cursor_dip,
                    max_mag,
                    dt,
                    hits,
                    icon_cache,
                    hover_weights,
                    &mut any_animating,
                );
            })?;
        }

        Ok(any_animating)
    }

    /// Renders a Dock preview offscreen on the real GPU pipeline for `--render-snapshot`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_snapshot(
        device: &RenderDevice,
        monitor: &MonitorInfo,
        cfg: &MiniGlassConfig,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        hw: &HardwareSnapshot,
        media: &MediaSnapshot,
        audio: &AudioStatus,
        clock_str: (&str, &str),
        alarm_lbl: Option<&str>,
        backdrop_srv: Option<&ID3D11ShaderResourceView>,
    ) -> Result<(DockRect, Vec<u8>)> {
        let mcfg = cfg.dock.config_for_monitor(&monitor.id);
        let scfg = surface_cfg(&mcfg);
        let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
        let len_dip = compute_dock_length_dip(cfg, &mcfg, 0, media, alarm_lbl);
        let rect = compute_dock_rect(
            monitor,
            &scfg,
            len_dip,
            surface_thick_dip(is_vertical),
            0.0,
        );
        let sw = rect.width.max(16) as f32;
        let sh = rect.height.max(16) as f32;
        let glass = make_dock_glass_uniform(
            tokens,
            accent,
            sw,
            sh,
            monitor.scale_factor,
            0.0,
            0.0,
            None,
        );

        let dwrite = device.dwrite_factory.clone();
        let d2d_factory = device.d2d_factory.clone();
        let mut hits = Vec::new();
        let mut icon_cache = HashMap::new();
        let mut hover_weights = HashMap::new();
        let mut anim = false;
        let now_str = (clock_str.0.to_string(), clock_str.1.to_string());
        let empty_all: Vec<RunningWindow> = Vec::new();
        let empty_running: Vec<&RunningWindow> = Vec::new();

        let bgra = render_offscreen_glass_bgra(
            device,
            rect.width.max(16) as u32,
            rect.height.max(16) as u32,
            monitor.scale_factor,
            backdrop_srv,
            &[glass],
            |ctx, dip_w, dip_h| {
                draw_dock_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    mcfg.position,
                    &mcfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    audio,
                    &now_str,
                    &cfg.dock.pinned_apps,
                    &empty_all,
                    &empty_running,
                    alarm_lbl,
                    None,
                    cfg.dock.hover_magnification.clamp(1.0, 1.22),
                    0.016,
                    &mut hits,
                    &mut icon_cache,
                    &mut hover_weights,
                    &mut anim,
                );
            },
        )?;
        Ok((rect, bgra))
    }
}

fn horizontal_clock_width_dip(cfg: &MiniGlassConfig) -> f32 {
    if cfg.dock.clock_show_seconds || !cfg.dock.clock_24h {
        70.0
    } else {
        58.0
    }
}

fn horizontal_media_width_dip(media: &MediaSnapshot) -> f32 {
    if media.active && !media.title.is_empty() {
        200.0
    } else {
        76.0
    }
}

fn compute_horizontal_right_width_dip(
    cfg: &MiniGlassConfig,
    mcfg: &miniglass_core::DockMonitorConfig,
    media: &MediaSnapshot,
    alarm_lbl: Option<&str>,
) -> f32 {
    let mut w = 12.0; // right inner margin
    let mut has_prev = false;
    if mcfg.show_tray_button {
        w += 32.0;
        has_prev = true;
    }
    if mcfg.show_clock {
        if has_prev {
            w += 8.0;
        }
        w += horizontal_clock_width_dip(cfg);
        has_prev = true;
    }
    if mcfg.show_alarms_badge && alarm_lbl.is_some() {
        if has_prev {
            w += 17.0;
        }
        w += 66.0;
        has_prev = true;
    }
    if mcfg.show_quick_controls {
        if has_prev {
            w += 17.0;
        }
        w += 60.0;
        has_prev = true;
    }
    if mcfg.show_hardware_stats {
        if has_prev {
            w += 17.0;
        }
        w += 138.0;
        has_prev = true;
    }
    if mcfg.show_media_controls {
        if has_prev {
            w += 17.0;
        }
        w += horizontal_media_width_dip(media);
        has_prev = true;
    }
    if has_prev {
        // Apps -> System island hairline divider (6 + 1 + 10)
        w += 17.0;
    }
    w
}

fn compute_vertical_bottom_height_dip(
    mcfg: &miniglass_core::DockMonitorConfig,
    alarm_lbl: Option<&str>,
) -> f32 {
    let mut bh = 10.0; // bottom inner margin
    let mut has_prev = false;
    if mcfg.show_tray_button {
        bh += 32.0;
        has_prev = true;
    }
    if mcfg.show_clock {
        if has_prev {
            bh += 6.0;
        }
        bh += 31.0;
        has_prev = true;
    }
    if mcfg.show_alarms_badge && alarm_lbl.is_some() {
        if has_prev {
            bh += 7.0;
        }
        bh += 22.0;
        has_prev = true;
    }
    if mcfg.show_quick_controls {
        if has_prev {
            bh += 6.0;
        }
        bh += 34.0;
        has_prev = true;
    }
    if mcfg.show_hardware_stats {
        if has_prev {
            bh += 14.0;
        }
        bh += 32.0;
        has_prev = true;
    }
    if mcfg.show_media_controls {
        if has_prev {
            bh += 14.0;
        }
        bh += 44.0;
        has_prev = true;
    }
    if has_prev {
        // Apps -> System island hairline divider (6 + 1 + 7)
        bh += 14.0;
    }
    bh
}

fn compute_dock_length_dip(
    cfg: &MiniGlassConfig,
    mcfg: &miniglass_core::DockMonitorConfig,
    unpinned_count: usize,
    media: &MediaSnapshot,
    alarm_lbl: Option<&str>,
) -> f32 {
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    let app_count = cfg.dock.pinned_apps.len() + unpinned_count;
    let slot_step = 42.0f32;
    let capsule_len = if is_vertical {
        let top_len = 60.0 + app_count as f32 * slot_step;
        (top_len + compute_vertical_bottom_height_dip(mcfg, alarm_lbl)).max(220.0)
    } else {
        let left_len = 63.0 + app_count as f32 * slot_step;
        (left_len + compute_horizontal_right_width_dip(cfg, mcfg, media, alarm_lbl)).max(250.0)
    };
    capsule_len + SHADOW_PAD_DIP * 2.0
}

#[allow(clippy::too_many_arguments)]
fn make_dock_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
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

    make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad_px, pad_px, cap_w_px, cap_h_px],
        cap_radius_px,
        time_sec,
        hover,
        cursor_px,
    )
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

/// Crisp Direct2D MiniGlass Liquid Lens icon without any square box halo.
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
    // Subtle off-center top-left optical specular highlight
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

/// Sleek obsidian squircle Terminal icon (`>_`) without a harsh white outline box.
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
    hwnd_raw: isize,
    icon_rect: [f32; 4],
    accent: [f32; 4],
    icon_cache: &mut HashMap<String, ID2D1Bitmap1>,
) {
    if exec_path == "miniglass://settings" {
        draw_miniglass_lens_icon(ctx, icon_rect, accent);
        return;
    }

    if !icon_cache.contains_key(cache_key) {
        if let Some(ext) = extract_window_hicon(hwnd_raw, exec_path, icon_path) {
            if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                icon_cache.insert(cache_key.to_string(), bmp);
            }
        }
    }

    if let Some(bmp) = icon_cache.get(cache_key) {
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
    hwnd_raw: isize,
    is_running: bool,
    is_foreground: bool,
    accent: [f32; 4],
    text_sec: [f32; 4],
    hover_bg: [f32; 4],
    icon_cache: &mut HashMap<String, ID2D1Bitmap1>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let is_vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    let slot_cx = slot[0] + slot[2] * 0.5;
    let slot_cy = slot[1] + slot[3] * 0.5;

    let hovered = pt_in_rect(cursor_dip, slot);
    let h_t = step_hover(hover_weights, cache_key, hovered, dt, any_animating);

    let target_scale = if strip_active {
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
        let aura_sz = (sz + 6.0).min(39.0);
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
            [accent[0], accent[1], accent[2], 0.20 * h_t],
            0.7,
        );
    }

    draw_app_icon(
        ctx,
        d2d_factory,
        cache_key,
        exec_path,
        icon_path,
        hwnd_raw,
        icon_rect,
        accent,
        icon_cache,
    );

    if is_running {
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
fn draw_dock_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    position: DockPosition,
    mcfg: &miniglass_core::DockMonitorConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    audio: &AudioStatus,
    now_str: &(String, String),
    pinned: &[miniglass_core::config::PinnedApp],
    all_running: &[RunningWindow],
    unpinned_running: &[&RunningWindow],
    alarm_lbl: Option<&str>,
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, ID2D1Bitmap1>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let is_vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    let pad = SHADOW_PAD_DIP;
    let cap_x = pad;
    let cap_y = pad;
    let cap_w = (dip_w - pad * 2.0).max(20.0);
    let cap_h = (dip_h - pad * 2.0).max(20.0);
    // Avoid drawing clipped contents during transient horizontal<->vertical morph frames
    if (is_vertical && cap_w > cap_h) || (!is_vertical && cap_h > cap_w) {
        return;
    }
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let div_col = hairline_color(tokens, 0.17);
    let hover_bg = surface_fill(tokens, 0.14);
    let slot_step = 42.0f32;
    let cap_bounds = [cap_x, cap_y, cap_w, cap_h];

    if is_vertical {
        let center_x = cap_x + cap_w * 0.5;
        let mut cur = cap_y + 10.0;

        let orb_rect = [center_x - 17.0, cur, 34.0, 34.0];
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
        cur += 41.0;

        draw_hairline_h(ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
        cur += 9.0;

        // Bottom-up layout for System Island so apps fill cleanly between top and bottom
        let mut bottom = cap_y + cap_h - 10.0;
        let mut has_bottom = false;

        if mcfg.show_tray_button {
            bottom -= 32.0;
            let r = [center_x - 16.0, bottom, 32.0, 32.0];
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
                [center_x - 12.0, bottom + 4.0, 24.0, 24.0],
                gear_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Settings,
            });
            has_bottom = true;
        }

        if mcfg.show_clock {
            if has_bottom {
                bottom -= 6.0;
            }
            bottom -= 31.0;
            let r = [cap_x + 4.0, bottom, cap_w - 8.0, 31.0];
            let time_size = if now_str.0.len() > 5 { 10.0 } else { 12.5 };
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.0,
                [r[0], r[1], r[2], 17.0],
                time_size,
                600,
                text_pri,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.1,
                [r[0], r[1] + 16.0, r[2], 14.0],
                9.0,
                500,
                text_sec,
            );
            has_bottom = true;
        }

        if mcfg.show_alarms_badge {
            if let Some(lbl) = alarm_lbl {
                if has_bottom {
                    bottom -= 7.0;
                }
                bottom -= 22.0;
                let r = [cap_x + 6.0, bottom, cap_w - 12.0, 22.0];
                draw_glass_pill(
                    ctx,
                    r,
                    11.0,
                    [accent[0], accent[1], accent[2], 0.15],
                    [accent[0], accent[1], accent[2], 0.34],
                    0.75,
                );
                draw_text_centered(ctx, dwrite, lbl, r, 9.5, 600, text_pri);
                has_bottom = true;
            }
        }

        if mcfg.show_quick_controls {
            if has_bottom {
                bottom -= 6.0;
            }
            bottom -= 34.0;
            let r = [center_x - 19.0, bottom, 38.0, 34.0];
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
            draw_speaker_icon(
                ctx,
                d2d_factory,
                [center_x - 8.5, bottom + 2.0, 17.0, 16.0],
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
                [cap_x + 4.0, bottom + 18.0, cap_w - 8.0, 14.0],
                9.2,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::VolumeMute,
            });
            has_bottom = true;
        }

        if mcfg.show_hardware_stats {
            if has_bottom {
                bottom -= 7.0;
                draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
                bottom -= 6.0;
            }
            bottom -= 32.0;
            let row1 = [cap_x + 7.0, bottom, cap_w - 14.0, 15.0];
            let row2 = [cap_x + 7.0, bottom + 16.0, cap_w - 14.0, 15.0];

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
            has_bottom = true;
        }

        if mcfg.show_media_controls {
            if has_bottom {
                bottom -= 7.0;
                draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
                bottom -= 6.0;
            }
            bottom -= 44.0;
            let play_r = [center_x - 19.0, bottom, 38.0, 22.0];
            let prev_r = [center_x - 19.0, bottom + 24.0, 18.0, 18.0];
            let next_r = [center_x + 1.0, bottom + 24.0, 18.0, 18.0];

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
            has_bottom = true;
        }

        if has_bottom {
            bottom -= 7.0;
            draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
            bottom -= 6.0;
        }

        let apps_strip_rect = [cap_x, cur, cap_w, (bottom - cur).max(0.0)];
        let strip_active = pt_in_rect(cursor_dip, apps_strip_rect);

        for app in pinned {
            if cur + slot_step > bottom + 2.0 {
                break;
            }
            let slot = [cap_x + 4.0, cur, cap_w - 8.0, 40.0];
            let matched_win = all_running.iter().find(|w| app_matches_window(app, &w.exe_path));
            let win_hwnd = matched_win.map(|w| w.hwnd_raw).unwrap_or(0);
            let win_exe = matched_win
                .map(|w| w.exe_path.as_str())
                .unwrap_or(&app.exec_path);
            let cache_key = format!("pin:{}:{}:{}", app.exec_path, app.args, app.icon_path);

            draw_app_slot(
                ctx,
                d2d_factory,
                position,
                cap_bounds,
                slot,
                29.0,
                strip_active,
                cursor_dip,
                max_mag,
                dt,
                &cache_key,
                win_exe,
                &app.icon_path,
                win_hwnd,
                matched_win.is_some(),
                matched_win.is_some_and(|w| w.is_foreground),
                accent,
                text_sec,
                hover_bg,
                icon_cache,
                hover_weights,
                any_animating,
            );
            hits.push(DockHitZone {
                rect: slot,
                kind: HitAction::PinnedApp {
                    exec: app.exec_path.clone(),
                    args: app.args.clone(),
                    running_hwnd: matched_win.map(|w| w.hwnd_raw),
                },
            });
            cur += slot_step;
        }

        if mcfg.show_running_apps {
            for w in unpinned_running {
                if cur + slot_step > bottom + 2.0 {
                    break;
                }
                let slot = [cap_x + 4.0, cur, cap_w - 8.0, 40.0];
                let cache_key = format!("hwnd:{}", w.hwnd_raw);

                draw_app_slot(
                    ctx,
                    d2d_factory,
                    position,
                    cap_bounds,
                    slot,
                    28.5,
                    strip_active,
                    cursor_dip,
                    max_mag,
                    dt,
                    &cache_key,
                    &w.exe_path,
                    "",
                    w.hwnd_raw,
                    true,
                    w.is_foreground,
                    accent,
                    text_sec,
                    hover_bg,
                    icon_cache,
                    hover_weights,
                    any_animating,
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

    let orb_rect = [cur, center_y - 17.0, 34.0, 34.0];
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
            [accent[0], accent[1], accent[2], 0.32 * h_win],
            0.8,
        );
    }
    draw_win11_logo(ctx, orb_rect, 1.0 + 0.08 * h_win);
    hits.push(DockHitZone {
        rect: orb_rect,
        kind: HitAction::Launcher,
    });
    cur += 42.0;

    draw_hairline_v(ctx, cur, center_y - 11.0, 22.0, div_col);
    cur += 9.0;

    // Draw right-side System Island first (right-to-left) to know exact boundary for apps
    let mut right = cap_x + cap_w - 12.0;
    let mut has_right = false;

    if mcfg.show_tray_button {
        right -= 32.0;
        let r = [right, center_y - 16.0, 32.0, 32.0];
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
            kind: HitAction::Settings,
        });
        has_right = true;
    }

    if mcfg.show_clock {
        if has_right {
            right -= 8.0;
        }
        let cw = if now_str.0.len() > 5 { 70.0 } else { 58.0 };
        right -= cw;
        let r = [right, center_y - 16.0, cw, 32.0];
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
        has_right = true;
    }

    if mcfg.show_alarms_badge {
        if let Some(lbl) = alarm_lbl {
            if has_right {
                right -= 8.5;
                draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
                right -= 8.5;
            }
            right -= 66.0;
            let r = [right, center_y - 12.5, 66.0, 25.0];
            draw_glass_pill(
                ctx,
                r,
                12.5,
                [accent[0], accent[1], accent[2], 0.15],
                [accent[0], accent[1], accent[2], 0.34],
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
                [r[0] + 23.0, r[1], 38.0, r[3]],
                10.5,
                600,
                text_pri,
                false,
            );
            has_right = true;
        }
    }

    if mcfg.show_quick_controls {
        if has_right {
            right -= 8.5;
            draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
            right -= 8.5;
        }
        right -= 60.0;
        let r = [right, center_y - 15.0, 60.0, 30.0];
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
            [start_x + icon_w + gap, r[1], (lbl_w + 4.0).min(r[2] - icon_w - gap), r[3]],
            10.5,
            500,
            text_pri,
            false,
        );
        hits.push(DockHitZone {
            rect: r,
            kind: HitAction::VolumeMute,
        });
        has_right = true;
    }

    if mcfg.show_hardware_stats && right - cur > 170.0 {
        if has_right {
            right -= 8.5;
            draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
            right -= 8.5;
        }
        right -= 138.0;
        let r = [right, center_y - 15.0, 138.0, 30.0];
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
        has_right = true;
    }

    if mcfg.show_media_controls && right - cur > 100.0 {
        if has_right {
            right -= 8.5;
            draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
            right -= 8.5;
        }
        let block_w = horizontal_media_width_dip(media);
        right -= block_w;
        let r = [right, center_y - 15.0, block_w, 30.0];
        let ctrl_x = if media.active && !media.title.is_empty() {
            draw_status_dot(
                ctx,
                r[0] + 4.0,
                center_y,
                5.5,
                if media.is_playing { accent } else { text_sec },
            );
            let title = truncate_str(&media.title, 16);
            draw_text_vcenter(
                ctx,
                dwrite,
                &title,
                [r[0] + 12.0, r[1], 106.0, r[3]],
                10.8,
                500,
                text_pri,
                false,
            );
            r[0] + 122.0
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
            [accent[0], accent[1], accent[2], if media.is_playing { 0.24 } else { 0.0 }],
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
        has_right = true;
    }

    let apps_limit = if has_right {
        right -= 8.5;
        draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
        right - 8.5
    } else {
        cap_x + cap_w - 10.0
    };

    let apps_strip_rect = [cur, cap_y, (apps_limit - cur).max(0.0), cap_h];
    let strip_active = pt_in_rect(cursor_dip, apps_strip_rect);

    for app in pinned {
        if cur + slot_step - 2.0 > apps_limit + 1.0 {
            break;
        }
        let slot = [cur, cap_y + 3.0, slot_step - 2.0, cap_h - 6.0];
        let matched_win = all_running.iter().find(|w| app_matches_window(app, &w.exe_path));
        let win_hwnd = matched_win.map(|w| w.hwnd_raw).unwrap_or(0);
        let win_exe = matched_win
            .map(|w| w.exe_path.as_str())
            .unwrap_or(&app.exec_path);
        let cache_key = format!("pin:{}:{}:{}", app.exec_path, app.args, app.icon_path);

        draw_app_slot(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            slot,
            29.5,
            strip_active,
            cursor_dip,
            max_mag,
            dt,
            &cache_key,
            win_exe,
            &app.icon_path,
            win_hwnd,
            matched_win.is_some(),
            matched_win.is_some_and(|w| w.is_foreground),
            accent,
            text_sec,
            hover_bg,
            icon_cache,
            hover_weights,
            any_animating,
        );
        hits.push(DockHitZone {
            rect: slot,
            kind: HitAction::PinnedApp {
                exec: app.exec_path.clone(),
                args: app.args.clone(),
                running_hwnd: matched_win.map(|w| w.hwnd_raw),
            },
        });
        cur += slot_step;
    }

    if mcfg.show_running_apps {
        for w in unpinned_running {
            if cur + slot_step - 2.0 > apps_limit + 1.0 {
                break;
            }
            let slot = [cur, cap_y + 3.0, slot_step - 2.0, cap_h - 6.0];
            let cache_key = format!("hwnd:{}", w.hwnd_raw);

            draw_app_slot(
                ctx,
                d2d_factory,
                position,
                cap_bounds,
                slot,
                28.5,
                strip_active,
                cursor_dip,
                max_mag,
                dt,
                &cache_key,
                &w.exe_path,
                "",
                w.hwnd_raw,
                true,
                w.is_foreground,
                accent,
                text_sec,
                hover_bg,
                icon_cache,
                hover_weights,
                any_animating,
            );
            hits.push(DockHitZone {
                rect: slot,
                kind: HitAction::RunningWin { hwnd: w.hwnd_raw },
            });
            cur += slot_step;
        }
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
    fn desired_work_area_expands_to_full_monitor_in_auto_hide_and_reserves_when_docked() {
        let mon = sample_monitor();
        let mut cfg = MiniGlassConfig::default();
        assert!(cfg.taskbar.hide_native);
        assert!(cfg.dock.enabled);
        assert!(cfg.dock.default_monitor.enabled);

        // AutoHide with hidden native taskbar -> full monitor bounds (zero bottom gap on maximize)
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AutoHide;
        let auto_rect = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("AutoHide with hide_native=true sets full work area");
        assert_eq!(rect_to_arr(auto_rect), [mon.x, mon.y, mon.x + mon.width, mon.y + mon.height]);

        // AlwaysOnTop with hidden native taskbar -> full monitor bounds
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AlwaysOnTop;
        let float_rect = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("AlwaysOnTop with hide_native=true sets full work area");
        assert_eq!(rect_to_arr(float_rect), [mon.x, mon.y, mon.x + mon.width, mon.y + mon.height]);

        // ReserveWorkArea -> shrunk bottom work area matching edge margin
        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;
        let res_rect = compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor)
            .expect("ReserveWorkArea reserves dock strip");
        assert!(res_rect.bottom < mon.y + mon.height);
        assert_eq!(res_rect.top, mon.y);

        // AutoHide with native taskbar restored -> returns None so Windows manages work area
        cfg.taskbar.hide_native = false;
        cfg.dock.default_monitor.visibility = DockVisibilityMode::AutoHide;
        assert!(compute_desired_work_area(&mon, &cfg, &cfg.dock.default_monitor).is_none());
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
            surface_thick_dip(false),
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

    #[test]
    fn horizontal_and_vertical_portrait_snapshots_render_cleanly() {
        let dev = RenderDevice::new().expect("render device");
        let cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let hw = HardwareSnapshot {
            cpu_percent: 24.0,
            gpu_percent: Some(38.0),
            gpu_temp_c: Some(54),
            ..Default::default()
        };
        let media = MediaSnapshot {
            active: true,
            is_playing: true,
            title: "Midnight Aurora".into(),
            ..Default::default()
        };
        let audio = AudioStatus {
            volume_percent: 68.0,
            muted: false,
        };

        let mon_h = sample_monitor();
        let (rect_h, bgra_h) = DockController::render_snapshot(
            &dev,
            &mon_h,
            &cfg,
            &tokens,
            tokens.default_accent,
            &hw,
            &media,
            &audio,
            ("21:42", "01 Dec"),
            Some("14:52"),
            None,
        )
        .expect("horizontal snapshot");
        assert!(rect_h.width > 700 && rect_h.height == 72);
        assert_eq!(bgra_h.len(), (rect_h.width * rect_h.height * 4) as usize);

        let mon_v = MonitorInfo {
            id: "DISPLAY3".into(),
            is_primary: false,
            x: 0,
            y: 0,
            width: 1080,
            height: 1920,
            work_x: 0,
            work_y: 0,
            work_width: 1080,
            work_height: 1920,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 75,
            is_portrait: true,
            hmonitor_raw: 0,
        };
        let mut vcfg = cfg.clone();
        let mut vm = vcfg.dock.default_monitor.clone();
        vm.position = DockPosition::Left;
        vcfg.dock.per_monitor.insert("DISPLAY3".into(), vm);
        let (rect_v, bgra_v) = DockController::render_snapshot(
            &dev,
            &mon_v,
            &vcfg,
            &tokens,
            tokens.default_accent,
            &hw,
            &media,
            &audio,
            ("21:42", "01 Dec"),
            Some("14:52"),
            None,
        )
        .expect("vertical portrait snapshot");
        assert!(rect_v.width == 74 && rect_v.height > 400 && rect_v.height < 800);
        assert_eq!(bgra_v.len(), (rect_v.width * rect_v.height * 4) as usize);
    }
}
