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
    create_bitmap_from_hicon, draw_glass_pill, draw_text, draw_text_centered, CompositionSurface,
    RenderDevice, SpringValue, WindowPlacement,
};

use crate::layout::{
    compute_dock_rect, compute_reserved_work_area, hover_magnification_factor, DockRect,
};
use crate::windows_enum::{
    app_matches_window, activate_or_toggle_window, enumerate_running_windows, extract_window_hicon,
    launch_app, RunningWindow,
};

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
            let reserved_rect = compute_reserved_work_area(m, &mcfg, 66.0);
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

            let init_len = 760.0;
            let rect = compute_dock_rect(m, &mcfg, init_len, 66.0, 0.0);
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
                    let r = compute_reserved_work_area(&inst.monitor, &mcfg, 66.0);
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
                    let r = compute_reserved_work_area(&inst.monitor, &mcfg, 66.0);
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
            let base_rect =
                compute_dock_rect(&inst.monitor, &mcfg, inst.last_length_dip, 66.0, 0.0);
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
            let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);

            // Auto-hide cursor edge logic
            let dock_thick_dip = 66.0;
            let base_rect = compute_dock_rect(&inst.monitor, &mcfg, inst.last_length_dip, dock_thick_dip, 0.0);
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

            // Compute dynamic dock length in DIP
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
            let mut len_dip = 74.0 + app_count as f32 * 48.0;
            if is_vertical {
                if mcfg.show_quick_controls {
                    len_dip += 48.0;
                }
                if mcfg.show_alarms_badge && self.active_alarm_label.is_some() {
                    len_dip += 38.0;
                }
                if mcfg.show_clock {
                    len_dip += 48.0;
                }
                if mcfg.show_tray_button {
                    len_dip += 46.0;
                }
                len_dip = len_dip.max(220.0);
            } else {
                if mcfg.show_media_controls {
                    len_dip += 172.0;
                }
                if mcfg.show_hardware_stats {
                    len_dip += 146.0;
                }
                if mcfg.show_quick_controls {
                    len_dip += 74.0;
                }
                if mcfg.show_alarms_badge && self.active_alarm_label.is_some() {
                    len_dip += 66.0;
                }
                if mcfg.show_clock {
                    len_dip += 88.0;
                }
                if mcfg.show_tray_button {
                    len_dip += 46.0;
                }
                len_dip = len_dip.max(260.0);
            }
            inst.last_length_dip = len_dip;

            let rect = compute_dock_rect(
                &inst.monitor,
                &mcfg,
                len_dip,
                dock_thick_dip,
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
                let r = compute_reserved_work_area(&inst.monitor, &mcfg, dock_thick_dip);
                set_monitor_work_area(r);
                inst.last_work_reserved = true;
                inst.last_reserved_rect = Some(rect_to_arr(r));
            }

            let sw = inst.surface.width as f32;
            let sh = inst.surface.height as f32;
            let cursor_px = inst
                .cursor_local
                .map(|[x, y]| [x * inst.monitor.scale_factor, y * inst.monitor.scale_factor])
                .unwrap_or([sw * 0.5, sh * 0.5]);

            let glass = make_glass_uniforms_from_theme(
                tokens,
                accent,
                sw,
                sh,
                [4.0, 4.0, (sw - 8.0).max(16.0), (sh - 8.0).max(16.0)],
                (tokens.corner_radius * inst.monitor.scale_factor).min(sw.min(sh) * 0.46),
                time_sec,
                inst.hover_spring.value,
                cursor_px,
            );

            let dwrite = inst.surface.device.dwrite_factory.clone();
            let cursor_dip = inst.cursor_local;
            let pinned = &cfg.dock.pinned_apps;
            let running = &self.running_windows;
            let max_mag = cfg.dock.hover_magnification;
            let hits = &mut inst.hits;
            hits.clear();
            let icon_cache = &mut inst.icon_cache;
            let alarm_lbl = &self.active_alarm_label;

            inst.surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
                let text_pri = tokens.text_primary;
                let text_sec = tokens.text_secondary;

                if is_vertical {
                    let center_x = dip_w * 0.5;
                    let mut cur = 14.0f32;

                    // 1. Launcher Orb
                    let orb_rect = [center_x - 20.0, cur, 40.0, 40.0];
                    draw_glass_pill(
                        ctx,
                        orb_rect,
                        13.0,
                        [accent[0], accent[1], accent[2], 0.28],
                        [accent[0], accent[1], accent[2], 0.72],
                        1.2,
                    );
                    draw_text_centered(ctx, &dwrite, "✦", orb_rect, 17.0, 600, text_pri);
                    hits.push(DockHitZone {
                        rect: orb_rect,
                        kind: HitAction::Launcher,
                    });
                    cur += 48.0;

                    // Horizontal Divider
                    draw_glass_pill(
                        ctx,
                        [15.0, cur, dip_w - 30.0, 1.2],
                        0.5,
                        [text_sec[0], text_sec[1], text_sec[2], 0.25],
                        [0.0; 4],
                        0.0,
                    );
                    cur += 10.0;

                    let mut bottom = dip_h - 14.0;
                    if mcfg.show_tray_button {
                        bottom -= 36.0;
                        let r = [center_x - 18.0, bottom, 36.0, 36.0];
                        draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.16], 1.0);
                        draw_text_centered(ctx, &dwrite, "⚙", r, 15.0, 500, text_pri);
                        hits.push(DockHitZone {
                            rect: r,
                            kind: HitAction::Settings,
                        });
                        bottom -= 8.0;
                    }
                    if mcfg.show_clock {
                        bottom -= 38.0;
                        let r = [8.0, bottom, dip_w - 16.0, 38.0];
                        draw_text_centered(ctx, &dwrite, &now_str.0, [r[0], r[1], r[2], 20.0], 12.5, 600, text_pri);
                        draw_text_centered(ctx, &dwrite, &now_str.1, [r[0], r[1] + 18.0, r[2], 16.0], 9.5, 400, text_sec);
                        bottom -= 8.0;
                    }
                    if mcfg.show_alarms_badge {
                        if let Some(lbl) = alarm_lbl {
                            bottom -= 28.0;
                            let r = [8.0, bottom, dip_w - 16.0, 28.0];
                            draw_glass_pill(ctx, r, 9.0, [accent[0], accent[1], accent[2], 0.20], accent, 1.0);
                            draw_text_centered(ctx, &dwrite, lbl, r, 10.0, 600, text_pri);
                            bottom -= 8.0;
                        }
                    }
                    if mcfg.show_quick_controls {
                        bottom -= 36.0;
                        let r = [center_x - 22.0, bottom, 44.0, 36.0];
                        draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.15], 1.0);
                        let lbl = if audio.muted {
                            "🔇".to_string()
                        } else {
                            format!("{}%", audio.volume_percent.round() as i32)
                        };
                        draw_text_centered(ctx, &dwrite, &lbl, r, 11.0, 500, text_pri);
                        hits.push(DockHitZone {
                            rect: r,
                            kind: HitAction::VolumeMute,
                        });
                        bottom -= 8.0;
                    }

                    // Pinned Apps vertically
                    for app in pinned {
                        if cur + 48.0 > bottom {
                            break;
                        }
                        let mag = cursor_dip
                            .map(|[_, my]| hover_magnification_factor(my - (cur + 21.0), 75.0, max_mag))
                            .unwrap_or(1.0);
                        let sz = 40.0 * mag;
                        let r = [center_x - sz * 0.5, cur + (42.0 - sz) * 0.5, sz, sz];
                        let is_open = running
                            .iter()
                            .any(|w| app_matches_window(&app.exec_path, &w.exe_path));
                        draw_glass_pill(
                            ctx,
                            r,
                            12.0,
                            [1.0, 1.0, 1.0, if mag > 1.05 { 0.16 } else { 0.08 }],
                            [1.0, 1.0, 1.0, 0.18],
                            1.0,
                        );
                        if !icon_cache.contains_key(&app.exec_path) {
                            if let Some(ext) = extract_window_hicon(0, &app.exec_path) {
                                if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                    icon_cache.insert(app.exec_path.clone(), bmp);
                                }
                            }
                        }
                        if let Some(bmp) = icon_cache.get(&app.exec_path) {
                            unsafe {
                                let pad = sz * 0.18;
                                ctx.DrawBitmap(
                                    bmp,
                                    Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                        left: r[0] + pad,
                                        top: r[1] + pad,
                                        right: r[0] + sz - pad,
                                        bottom: r[1] + sz - pad,
                                    }),
                                    1.0,
                                    windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR,
                                    None,
                                    None,
                                );
                            }
                        } else {
                            let initial = app.name.chars().next().unwrap_or('A').to_string();
                            draw_text_centered(ctx, &dwrite, &initial, r, 15.0, 600, text_pri);
                        }
                        if is_open {
                            draw_glass_pill(
                                ctx,
                                [dip_w - 9.0, cur + 17.0, 3.0, 8.0],
                                1.5,
                                accent,
                                [0.0; 4],
                                0.0,
                            );
                        }
                        hits.push(DockHitZone {
                            rect: [8.0, cur, dip_w - 16.0, 44.0],
                            kind: HitAction::PinnedApp {
                                exec: app.exec_path.clone(),
                                args: app.args.clone(),
                            },
                        });
                        cur += 48.0;
                    }

                    // Running Apps vertically
                    if mcfg.show_running_apps {
                        for w in &unpinned_running {
                            if cur + 46.0 > bottom {
                                break;
                            }
                            let mag = cursor_dip
                                .map(|[_, my]| hover_magnification_factor(my - (cur + 21.0), 75.0, max_mag))
                                .unwrap_or(1.0);
                            let sz = 38.0 * mag;
                            let r = [center_x - sz * 0.5, cur + (42.0 - sz) * 0.5, sz, sz];
                            draw_glass_pill(
                                ctx,
                                r,
                                11.0,
                                [1.0, 1.0, 1.0, if w.is_foreground { 0.19 } else { 0.08 }],
                                [1.0, 1.0, 1.0, if w.is_foreground { 0.34 } else { 0.14 }],
                                1.0,
                            );
                            let cache_key = format!("hwnd:{}", w.hwnd_raw);
                            if !icon_cache.contains_key(&cache_key) {
                                if let Some(ext) = extract_window_hicon(w.hwnd_raw, &w.exe_path) {
                                    if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                        icon_cache.insert(cache_key.clone(), bmp);
                                    }
                                }
                            }
                            if let Some(bmp) = icon_cache.get(&cache_key) {
                                unsafe {
                                    let pad = sz * 0.18;
                                    ctx.DrawBitmap(
                                        bmp,
                                        Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                            left: r[0] + pad,
                                            top: r[1] + pad,
                                            right: r[0] + sz - pad,
                                            bottom: r[1] + sz - pad,
                                        }),
                                        1.0,
                                        windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR,
                                        None,
                                        None,
                                    );
                                }
                            } else {
                                let initial = w.title.chars().next().unwrap_or('W').to_string();
                                draw_text_centered(ctx, &dwrite, &initial, r, 14.0, 600, text_pri);
                            }
                            draw_glass_pill(
                                ctx,
                                [dip_w - 9.0, cur + 17.0, 3.0, 8.0],
                                1.5,
                                if w.is_foreground { accent } else { text_sec },
                                [0.0; 4],
                                0.0,
                            );
                            hits.push(DockHitZone {
                                rect: [8.0, cur, dip_w - 16.0, 44.0],
                                kind: HitAction::RunningWin { hwnd: w.hwnd_raw },
                            });
                            cur += 46.0;
                        }
                    }
                    return;
                }

                let mut cur = 14.0f32;
                let center_y = dip_h * 0.5;

                // 1. Launcher Orb button
                let orb_rect = [cur, center_y - 20.0, 40.0, 40.0];
                draw_glass_pill(
                    ctx,
                    orb_rect,
                    13.0,
                    [accent[0], accent[1], accent[2], 0.28],
                    [accent[0], accent[1], accent[2], 0.72],
                    1.2,
                );
                draw_text_centered(ctx, &dwrite, "✦", orb_rect, 17.0, 600, text_pri);
                hits.push(DockHitZone {
                    rect: orb_rect,
                    kind: HitAction::Launcher,
                });
                cur += 50.0;

                // Divider
                draw_glass_pill(
                    ctx,
                    [cur, 15.0, 1.2, dip_h - 30.0],
                    0.5,
                    [text_sec[0], text_sec[1], text_sec[2], 0.25],
                    [0.0; 4],
                    0.0,
                );
                cur += 10.0;

                // 2. Pinned Apps
                for app in pinned {
                    let mag = cursor_dip
                        .map(|[mx, _]| hover_magnification_factor(mx - (cur + 21.0), 75.0, max_mag))
                        .unwrap_or(1.0);
                    let sz = 40.0 * mag;
                    let r = [cur + (42.0 - sz) * 0.5, center_y - sz * 0.5, sz, sz];
                    let is_open = running
                        .iter()
                        .any(|w| app_matches_window(&app.exec_path, &w.exe_path));
                    draw_glass_pill(
                        ctx,
                        r,
                        12.0,
                        [1.0, 1.0, 1.0, if mag > 1.05 { 0.16 } else { 0.08 }],
                        [1.0, 1.0, 1.0, 0.18],
                        1.0,
                    );
                    if !icon_cache.contains_key(&app.exec_path) {
                        if let Some(ext) = extract_window_hicon(0, &app.exec_path) {
                            if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                icon_cache.insert(app.exec_path.clone(), bmp);
                            }
                        }
                    }
                    if let Some(bmp) = icon_cache.get(&app.exec_path) {
                        unsafe {
                            let pad = sz * 0.18;
                            ctx.DrawBitmap(
                                bmp,
                                Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                    left: r[0] + pad,
                                    top: r[1] + pad,
                                    right: r[0] + sz - pad,
                                    bottom: r[1] + sz - pad,
                                }),
                                1.0,
                                windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR,
                                None,
                                None,
                            );
                        }
                    } else {
                        let initial = app.name.chars().next().unwrap_or('A').to_string();
                        draw_text_centered(ctx, &dwrite, &initial, r, 15.0, 600, text_pri);
                    }
                    if is_open {
                        draw_glass_pill(
                            ctx,
                            [cur + 17.0, dip_h - 9.0, 8.0, 3.0],
                            1.5,
                            accent,
                            [0.0; 4],
                            0.0,
                        );
                    }
                    hits.push(DockHitZone {
                        rect: [cur, 8.0, 44.0, dip_h - 16.0],
                        kind: HitAction::PinnedApp {
                            exec: app.exec_path.clone(),
                            args: app.args.clone(),
                        },
                    });
                    cur += 48.0;
                }

                // 3. Running non-pinned windows
                if mcfg.show_running_apps {
                    for w in &unpinned_running {
                        if cur + 52.0 > dip_w - 380.0 {
                            break;
                        }
                        let mag = cursor_dip
                            .map(|[mx, _]| hover_magnification_factor(mx - (cur + 21.0), 75.0, max_mag))
                            .unwrap_or(1.0);
                        let sz = 38.0 * mag;
                        let r = [cur + (42.0 - sz) * 0.5, center_y - sz * 0.5, sz, sz];
                        draw_glass_pill(
                            ctx,
                            r,
                            11.0,
                            [1.0, 1.0, 1.0, if w.is_foreground { 0.19 } else { 0.08 }],
                            [1.0, 1.0, 1.0, if w.is_foreground { 0.34 } else { 0.14 }],
                            1.0,
                        );

                        let cache_key = format!("hwnd:{}", w.hwnd_raw);
                        if !icon_cache.contains_key(&cache_key) {
                            if let Some(ext) = extract_window_hicon(w.hwnd_raw, &w.exe_path) {
                                if let Some(bmp) = create_bitmap_from_hicon(ctx, ext.hicon) {
                                    icon_cache.insert(cache_key.clone(), bmp);
                                }
                            }
                        }
                        if let Some(bmp) = icon_cache.get(&cache_key) {
                            unsafe {
                                let pad = sz * 0.18;
                                ctx.DrawBitmap(
                                    bmp,
                                    Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                        left: r[0] + pad,
                                        top: r[1] + pad,
                                        right: r[0] + sz - pad,
                                        bottom: r[1] + sz - pad,
                                    }),
                                    1.0,
                                    windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR,
                                    None,
                                    None,
                                );
                            }
                        } else {
                            let initial = w.title.chars().next().unwrap_or('W').to_string();
                            draw_text_centered(ctx, &dwrite, &initial, r, 14.0, 600, text_pri);
                        }

                        draw_glass_pill(
                            ctx,
                            [cur + 17.0, dip_h - 9.0, 8.0, 3.0],
                            1.5,
                            if w.is_foreground { accent } else { text_sec },
                            [0.0; 4],
                            0.0,
                        );
                        hits.push(DockHitZone {
                            rect: [cur, 8.0, 44.0, dip_h - 16.0],
                            kind: HitAction::RunningWin { hwnd: w.hwnd_raw },
                        });
                        cur += 46.0;
                    }
                }

                // Right-aligned utility cluster
                let mut right = dip_w - 14.0;

                // Settings / Tray button
                if mcfg.show_tray_button {
                    right -= 36.0;
                    let r = [right, center_y - 18.0, 36.0, 36.0];
                    draw_glass_pill(ctx, r, 10.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.16], 1.0);
                    draw_text_centered(ctx, &dwrite, "⚙", r, 15.0, 500, text_pri);
                    hits.push(DockHitZone {
                        rect: r,
                        kind: HitAction::Settings,
                    });
                    right -= 8.0;
                }

                // Clock / Date
                if mcfg.show_clock {
                    right -= 78.0;
                    let r = [right, center_y - 19.0, 78.0, 38.0];
                    draw_text_centered(ctx, &dwrite, &now_str.0, [r[0], r[1], r[2], 20.0], 14.0, 600, text_pri);
                    draw_text_centered(ctx, &dwrite, &now_str.1, [r[0], r[1] + 19.0, r[2], 16.0], 10.5, 400, text_sec);
                    right -= 8.0;
                }

                // Alarms badge
                if mcfg.show_alarms_badge {
                    if let Some(lbl) = alarm_lbl {
                        right -= 60.0;
                        let r = [right, center_y - 15.0, 58.0, 30.0];
                        draw_glass_pill(ctx, r, 10.0, [accent[0], accent[1], accent[2], 0.20], accent, 1.0);
                        draw_text_centered(ctx, &dwrite, lbl, r, 11.5, 600, text_pri);
                        right -= 8.0;
                    }
                }

                // Quick Volume Control (scroll wheel adjusts!)
                if mcfg.show_quick_controls {
                    right -= 66.0;
                    let r = [right, center_y - 17.0, 64.0, 34.0];
                    draw_glass_pill(ctx, r, 11.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.15], 1.0);
                    let lbl = if audio.muted {
                        "🔇 Mute".to_string()
                    } else {
                        format!("🔊 {}%", audio.volume_percent.round() as i32)
                    };
                    draw_text_centered(ctx, &dwrite, &lbl, r, 11.5, 500, text_pri);
                    hits.push(DockHitZone {
                        rect: r,
                        kind: HitAction::VolumeMute,
                    });
                    right -= 8.0;
                }

                // Compact Hardware Stats
                if mcfg.show_hardware_stats && !is_vertical && right - cur > 290.0 {
                    right -= 138.0;
                    let r = [right, center_y - 17.0, 136.0, 34.0];
                    draw_glass_pill(ctx, r, 11.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.14], 1.0);
                    let stats_txt = match (hw.gpu_percent, hw.gpu_temp_c) {
                        (Some(g), Some(t)) => {
                            format!("CPU {:>2.0}%  GPU {:>2.0}% {}°", hw.cpu_percent, g, t)
                        }
                        _ => format!("CPU {:>2.0}%  RAM {:>2.0}%", hw.cpu_percent, hw.ram_percent),
                    };
                    draw_text_centered(ctx, &dwrite, &stats_txt, r, 11.0, 500, text_pri);
                    right -= 8.0;
                }

                // SMTC Mini Media Card
                if mcfg.show_media_controls && !is_vertical && right - cur > 175.0 {
                    right -= 164.0;
                    let r = [right, center_y - 18.0, 162.0, 36.0];
                    draw_glass_pill(ctx, r, 12.0, [1.0, 1.0, 1.0, 0.09], [1.0, 1.0, 1.0, 0.18], 1.0);
                    let title = if media.active && !media.title.is_empty() {
                        truncate_str(&media.title, 14)
                    } else {
                        "No Media".into()
                    };
                    draw_text(
                        ctx,
                        &dwrite,
                        &title,
                        [r[0] + 10.0, r[1] + 9.0, 74.0, 18.0],
                        11.5,
                        500,
                        text_pri,
                        false,
                        false,
                    );
                    let prev_r = [r[0] + 86.0, r[1] + 4.0, 22.0, 28.0];
                    let play_r = [r[0] + 109.0, r[1] + 4.0, 24.0, 28.0];
                    let next_r = [r[0] + 134.0, r[1] + 4.0, 22.0, 28.0];
                    draw_text_centered(ctx, &dwrite, "⏮", prev_r, 12.0, 500, text_sec);
                    draw_text_centered(
                        ctx,
                        &dwrite,
                        if media.is_playing { "⏸" } else { "▶" },
                        play_r,
                        12.0,
                        600,
                        accent,
                    );
                    draw_text_centered(ctx, &dwrite, "⏭", next_r, 12.0, 500, text_sec);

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
            &cfg.dock.config_for_monitor(&mon.id),
            dock.instances[0].last_length_dip,
            66.0,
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
