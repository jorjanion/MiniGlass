use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, WM_LBUTTONUP, WM_MOUSEMOVE};

use miniglass_core::{DockAlarmItem, DockPosition, MonitorInfo, ThemeTokens};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered,
    hairline_color, surface_fill, CompositionSurface, RenderDevice, SharedBackdrop,
    WindowPlacement,
};

use crate::layout::DockRect;
use crate::widgets_render::{
    compute_flyout_placement, force_foreground, make_deactivate_callback, pop_opacity_layer,
    push_opacity_layer, FlyoutTransition,
};

const FLYOUT_W_DIP: f32 = 286.0;
const FLYOUT_H_DIP: f32 = 256.0;
const FLYOUT_PAD_DIP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutTab {
    Timer,
    Stopwatch,
    Alarms,
}

#[derive(Debug, Clone)]
enum FlyoutHitKind {
    Tab(FlyoutTab),
    StartPause,
    Reset,
    PresetMins(u64),
    ToggleAlarm(usize),
    AddQuickAlarm,
    DeleteAlarm(usize),
    DismissRinging,
}

#[derive(Debug, Clone)]
struct FlyoutHit {
    rect: [f32; 4],
    kind: FlyoutHitKind,
}

pub struct DockTimerState {
    pub active_tab: FlyoutTab,
    pub stopwatch_running: bool,
    pub stopwatch_elapsed_secs: f32,
    pub countdown_running: bool,
    pub countdown_remaining_secs: f32,
    pub countdown_total_secs: f32,
    pub ringing_label: Option<String>,
    pub alarms: Vec<DockAlarmItem>,
    pub flyout_open: bool,
    pub flyout_monitor_id: String,
    surface: Option<CompositionSurface>,
    monitor: Option<MonitorInfo>,
    hits: Vec<FlyoutHit>,
    cursor_local: Option<[f32; 2]>,
    last_alarm_minute_checked: Option<(u16, u16)>,
    deactivated_flag: Arc<AtomicBool>,
    opened_at: Instant,
    closed_at: Option<Instant>,
    closed_monitor_id: String,
    transition: FlyoutTransition,
}

impl Default for DockTimerState {
    fn default() -> Self {
        Self {
            active_tab: FlyoutTab::Timer,
            stopwatch_running: false,
            stopwatch_elapsed_secs: 0.0,
            countdown_running: false,
            countdown_remaining_secs: 5.0 * 60.0,
            countdown_total_secs: 5.0 * 60.0,
            ringing_label: None,
            alarms: Vec::new(),
            flyout_open: false,
            flyout_monitor_id: String::new(),
            surface: None,
            monitor: None,
            hits: Vec::new(),
            cursor_local: None,
            last_alarm_minute_checked: None,
            deactivated_flag: Arc::new(AtomicBool::new(false)),
            opened_at: Instant::now(),
            closed_at: None,
            closed_monitor_id: String::new(),
            transition: FlyoutTransition::default(),
        }
    }
}

impl DockTimerState {
    pub fn sync_alarms_from_config(&mut self, cfg_alarms: &[DockAlarmItem]) {
        if self.alarms != cfg_alarms {
            self.alarms = cfg_alarms.to_vec();
        }
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn is_visible(&self) -> bool {
        self.flyout_open || self.transition.closing
    }

    pub fn is_open_active(&self) -> bool {
        self.flyout_open && !self.transition.closing
    }

    pub fn opened_elapsed(&self) -> Duration {
        self.opened_at.elapsed()
    }

    pub fn take_deactivated(&mut self) -> bool {
        if self.opened_at.elapsed() < Duration::from_millis(120) {
            self.deactivated_flag.store(false, Ordering::Release);
            return false;
        }
        self.deactivated_flag.swap(false, Ordering::AcqRel)
    }

    pub fn window_rect(&self) -> Option<RECT> {
        let surf = self.surface.as_ref()?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(surf.hwnd, &mut rect).ok()?;
        }
        Some(rect)
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.surface.as_ref().map(|s| s.hwnd)
    }

    pub fn apply_shared_backdrop(&mut self, bd: &SharedBackdrop) {
        if let Some(surf) = &mut self.surface {
            let [x, y] = self.transition.target_pos;
            let [w, h] = self.transition.size_px;
            surf.set_shared_backdrop(bd, x, y, w, h);
        }
    }

    pub fn active_monitor_id(&self) -> Option<&str> {
        if self.is_visible() && !self.flyout_monitor_id.is_empty() {
            Some(self.flyout_monitor_id.as_str())
        } else {
            None
        }
    }

    pub fn close_flyout(&mut self) {
        if !self.flyout_monitor_id.is_empty() {
            self.closed_monitor_id = self.flyout_monitor_id.clone();
        }
        self.closed_at = Some(Instant::now());
        if self.flyout_open && self.surface.is_some() {
            self.transition.start_close();
            self.hits.clear();
            self.cursor_local = None;
        } else {
            self.close_immediately();
        }
    }

    pub fn close_immediately(&mut self) {
        if !self.flyout_monitor_id.is_empty() {
            self.closed_monitor_id = self.flyout_monitor_id.clone();
        }
        if self.flyout_open || self.transition.closing {
            self.closed_at = Some(Instant::now());
        }
        self.flyout_open = false;
        self.transition.closing = false;
        self.surface = None;
        self.hits.clear();
        self.cursor_local = None;
    }

    pub fn handle_deactivate(&mut self, hwnd_raw: isize) {
        if self.owns_hwnd(hwnd_raw) {
            self.close_flyout();
        }
    }

    pub fn handle_key(&mut self, hwnd_raw: isize, vk: u16) -> bool {
        if self.owns_hwnd(hwnd_raw) && vk == 0x1B {
            self.close_flyout();
            return true;
        }
        false
    }

    fn should_suppress_reopen(&self, monitor_id: &str) -> bool {
        if self.flyout_open && self.flyout_monitor_id == monitor_id {
            return true;
        }
        self.closed_monitor_id == monitor_id
            && self
                .closed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(280))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_flyout(
        &mut self,
        device: &Arc<RenderDevice>,
        monitor: &MonitorInfo,
        position: DockPosition,
        dock_rect: DockRect,
        pill_center_x_dip: f32,
        pill_center_y_dip: f32,
        initial_backdrop: Option<&SharedBackdrop>,
    ) -> Result<()> {
        if self.flyout_open && self.flyout_monitor_id == monitor.id {
            if !self.transition.closing {
                self.close_flyout();
            }
            return Ok(());
        }
        if self.should_suppress_reopen(&monitor.id) {
            return Ok(());
        }
        self.closed_at = None;

        let pl = compute_flyout_placement(
            monitor,
            position,
            dock_rect,
            pill_center_x_dip,
            pill_center_y_dip,
            FLYOUT_W_DIP,
            FLYOUT_H_DIP,
            FLYOUT_PAD_DIP,
        );
        self.transition.start_open(&pl);

        self.deactivated_flag.store(false, Ordering::Release);
        let mut surface = CompositionSurface::new(
            device.clone(),
            "MiniGlassDockFlyout",
            "MiniGlass Timers & Alarms",
            WindowPlacement {
                x: self.transition.last_pos[0],
                y: self.transition.last_pos[1],
                width: pl.width,
                height: pl.height,
                topmost: true,
                click_through: false,
                no_activate: false,
            },
            monitor.scale_factor,
            Some(make_deactivate_callback(self.deactivated_flag.clone())),
        )?;
        if let Some(bd) = initial_backdrop {
            surface.set_shared_backdrop(bd, pl.x, pl.y, pl.width, pl.height);
        } else {
            surface.refresh_backdrop_blur_rect(pl.x, pl.y, pl.width, pl.height, 2);
        }
        surface.show();
        force_foreground(surface.hwnd);
        self.deactivated_flag.store(false, Ordering::Release);
        self.opened_at = Instant::now();

        self.surface = Some(surface);
        self.monitor = Some(monitor.clone());
        self.flyout_open = true;
        self.flyout_monitor_id = monitor.id.clone();
        Ok(())
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        let mut active = false;
        if self.stopwatch_running {
            self.stopwatch_elapsed_secs += dt;
            active = true;
        }
        if self.countdown_running {
            self.countdown_remaining_secs = (self.countdown_remaining_secs - dt).max(0.0);
            if self.countdown_remaining_secs <= 0.0 {
                self.countdown_running = false;
                self.ringing_label = Some("Timer Done!".into());
            } else {
                active = true;
            }
        }

        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let hm = (st.wHour, st.wMinute);
        if self.last_alarm_minute_checked != Some(hm) {
            self.last_alarm_minute_checked = Some(hm);
            for a in &self.alarms {
                if a.enabled && a.hour as u16 == st.wHour && a.minute as u16 == st.wMinute {
                    self.ringing_label = Some(if a.label.trim().is_empty() {
                        format!("{:02}:{:02}", a.hour, a.minute)
                    } else {
                        a.label.clone()
                    });
                    break;
                }
            }
        }

        active || self.ringing_label.is_some()
    }

    pub fn pill_badge(&self, external_alarm: Option<&str>) -> (Option<String>, bool) {
        if let Some(ref ring) = self.ringing_label {
            return (Some(ring.clone()), true);
        }
        if self.countdown_running {
            let s = self.countdown_remaining_secs.ceil() as u64;
            return (Some(format!("{:02}:{:02}", s / 60, s % 60)), true);
        }
        if self.stopwatch_running {
            let s = self.stopwatch_elapsed_secs as u64;
            return (Some(format!("{:02}:{:02}", s / 60, s % 60)), true);
        }
        if let Some(ext) = external_alarm {
            return (Some(ext.to_string()), true);
        }
        if let Some(next_alarm) = self.alarms.iter().find(|a| a.enabled) {
            return (
                Some(format!("{:02}:{:02}", next_alarm.hour, next_alarm.minute)),
                false,
            );
        }
        (None, false)
    }

    pub fn handle_mouse(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
    ) -> Option<Vec<DockAlarmItem>> {
        if !self.owns_hwnd(hwnd_raw) {
            return None;
        }
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);
        let dip_x = x_px as f32 / scale;
        let dip_y = y_px as f32 / scale;
        self.cursor_local = Some([dip_x, dip_y]);

        if msg == WM_MOUSEMOVE {
            return None;
        }
        if msg != WM_LBUTTONUP {
            return None;
        }

        let hit = self.hits.iter().rev().find(|h| {
            dip_x >= h.rect[0]
                && dip_x <= h.rect[0] + h.rect[2]
                && dip_y >= h.rect[1]
                && dip_y <= h.rect[1] + h.rect[3]
        });
        let hit = hit.cloned()?;

        let mut alarms_dirty = false;
        match hit.kind {
            FlyoutHitKind::Tab(tab) => self.active_tab = tab,
            FlyoutHitKind::DismissRinging => self.ringing_label = None,
            FlyoutHitKind::StartPause => match self.active_tab {
                FlyoutTab::Timer => {
                    if self.countdown_remaining_secs <= 0.0 {
                        self.countdown_remaining_secs = self.countdown_total_secs.max(60.0);
                    }
                    self.countdown_running = !self.countdown_running;
                    self.ringing_label = None;
                }
                FlyoutTab::Stopwatch => {
                    self.stopwatch_running = !self.stopwatch_running;
                }
                FlyoutTab::Alarms => {}
            },
            FlyoutHitKind::Reset => match self.active_tab {
                FlyoutTab::Timer => {
                    self.countdown_running = false;
                    self.countdown_remaining_secs = self.countdown_total_secs;
                    self.ringing_label = None;
                }
                FlyoutTab::Stopwatch => {
                    self.stopwatch_running = false;
                    self.stopwatch_elapsed_secs = 0.0;
                }
                FlyoutTab::Alarms => {}
            },
            FlyoutHitKind::PresetMins(mins) => {
                self.active_tab = FlyoutTab::Timer;
                self.countdown_total_secs = (mins * 60) as f32;
                self.countdown_remaining_secs = self.countdown_total_secs;
                self.countdown_running = true;
                self.ringing_label = None;
            }
            FlyoutHitKind::ToggleAlarm(idx) => {
                if let Some(a) = self.alarms.get_mut(idx) {
                    a.enabled = !a.enabled;
                    alarms_dirty = true;
                }
            }
            FlyoutHitKind::DeleteAlarm(idx) => {
                if idx < self.alarms.len() {
                    self.alarms.remove(idx);
                    alarms_dirty = true;
                }
            }
            FlyoutHitKind::AddQuickAlarm => {
                let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                let total_mins = (st.wHour as u32 * 60 + st.wMinute as u32 + 15) % (24 * 60);
                let id = format!("alarm-{}", self.alarms.len() + 1);
                self.alarms.push(DockAlarmItem {
                    id,
                    label: "Quick Alarm".into(),
                    hour: (total_mins / 60) as u8,
                    minute: (total_mins % 60) as u8,
                    enabled: true,
                });
                alarms_dirty = true;
            }
        }

        if alarms_dirty {
            Some(self.alarms.clone())
        } else {
            None
        }
    }

    pub fn render_flyout(
        &mut self,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        popup_opacity: f32,
        time_sec: f32,
        dt: f32,
    ) -> Result<bool> {
        if !self.flyout_open {
            return Ok(false);
        }
        let Some(ref mut surface) = self.surface else {
            return Ok(false);
        };
        let Some(ref mon) = self.monitor else {
            return Ok(false);
        };

        let sw = surface.width as f32;
        let sh = surface.height as f32;
        let pad_px = FLYOUT_PAD_DIP * mon.scale_factor;
        let cursor_px = self
            .cursor_local
            .map(|[x, y]| [x * mon.scale_factor, y * mon.scale_factor])
            .unwrap_or([sw * 0.5, sh * 0.5]);
        let mut glass = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [
                pad_px,
                pad_px,
                (sw - pad_px * 2.0).max(20.0),
                (sh - pad_px * 2.0).max(20.0),
            ],
            tokens.corner_radius.min(20.0) * mon.scale_factor,
            time_sec,
            if self.cursor_local.is_some() { 0.4 } else { 0.0 },
            cursor_px,
        );
        apply_surface_opacity(&mut glass, tokens, popup_opacity);
        let (animating, fade, finished_closing) =
            self.transition
                .step_and_apply(surface, mon.scale_factor, dt, &mut glass);
        if finished_closing {
            self.close_immediately();
            return Ok(false);
        }

        let dwrite = surface.device.dwrite_factory.clone();
        let active_tab = self.active_tab;
        let sw_running = self.stopwatch_running;
        let sw_elapsed = self.stopwatch_elapsed_secs;
        let cd_running = self.countdown_running;
        let cd_rem = self.countdown_remaining_secs;
        let ringing = self.ringing_label.clone();
        let alarms = self.alarms.clone();
        let cursor = self.cursor_local;
        let hits = &mut self.hits;
        hits.clear();

        surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
            let pushed = push_opacity_layer(ctx, fade);
            draw_flyout_d2d(
                ctx,
                &dwrite,
                dip_w,
                dip_h,
                tokens,
                accent,
                active_tab,
                sw_running,
                sw_elapsed,
                cd_running,
                cd_rem,
                ringing.as_deref(),
                &alarms,
                cursor,
                hits,
            );
            pop_opacity_layer(ctx, pushed);
        })?;
        Ok(animating)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_flyout_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    dip_w: f32,
    dip_h: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    active_tab: FlyoutTab,
    sw_running: bool,
    sw_elapsed: f32,
    cd_running: bool,
    cd_rem: f32,
    ringing: Option<&str>,
    alarms: &[DockAlarmItem],
    cursor: Option<[f32; 2]>,
    hits: &mut Vec<FlyoutHit>,
) {
    let pad = FLYOUT_PAD_DIP + 14.0;
    let ix = pad;
    let iy = pad;
    let iw = (dip_w - pad * 2.0).max(120.0);
    let ih = (dip_h - pad * 2.0).max(100.0);

    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let soft = surface_fill(tokens, 0.09);
    let line = hairline_color(tokens, 0.14);

    // Segmented tabs: Timer | Stopwatch | Alarms
    let tab_w = (iw - 8.0) / 3.0;
    for (idx, (tab, label)) in [
        (FlyoutTab::Timer, "Timer"),
        (FlyoutTab::Stopwatch, "Stopwatch"),
        (FlyoutTab::Alarms, "Alarms"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = [ix + idx as f32 * (tab_w + 4.0), iy, tab_w, 26.0];
        let is_active = active_tab == tab;
        let fill = if is_active {
            [accent[0], accent[1], accent[2], 0.24]
        } else {
            soft
        };
        let border = if is_active {
            [accent[0], accent[1], accent[2], 0.55]
        } else {
            [0.0; 4]
        };
        draw_glass_pill(ctx, r, 9.0, fill, border, 0.8);
        draw_text_centered(
            ctx,
            dwrite,
            label,
            r,
            11.0,
            if is_active { 600 } else { 500 },
            if is_active { pri } else { sec },
        );
        hits.push(FlyoutHit {
            rect: r,
            kind: FlyoutHitKind::Tab(tab),
        });
    }

    draw_hairline_h(ctx, ix, iy + 34.0, iw, line);

    if let Some(ring) = ringing {
        let banner = [ix, iy + 40.0, iw, 26.0];
        draw_glass_pill(
            ctx,
            banner,
            9.0,
            [accent[0], accent[1], accent[2], 0.30],
            accent,
            0.9,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &format!("{ring} (Click to dismiss)"),
            banner,
            11.0,
            600,
            pri,
        );
        hits.push(FlyoutHit {
            rect: banner,
            kind: FlyoutHitKind::DismissRinging,
        });
    }

    let body_y = iy + if ringing.is_some() { 72.0 } else { 44.0 };
    let body_h = (iy + ih - body_y).max(60.0);

    match active_tab {
        FlyoutTab::Timer | FlyoutTab::Stopwatch => {
            let readout = if active_tab == FlyoutTab::Stopwatch {
                let total = sw_elapsed.max(0.0);
                let mins = (total as u64) / 60;
                let secs = (total as u64) % 60;
                let tenths = ((total * 10.0) as u64) % 10;
                format!("{mins:02}:{secs:02}.{tenths}")
            } else {
                let s = cd_rem.ceil().max(0.0) as u64;
                format!("{:02}:{:02}", s / 60, s % 60)
            };
            draw_text_centered(
                ctx,
                dwrite,
                &readout,
                [ix, body_y + 4.0, iw, 48.0],
                34.0,
                600,
                pri,
            );

            let running = if active_tab == FlyoutTab::Stopwatch {
                sw_running
            } else {
                cd_running
            };
            let btn_y = body_y + 62.0;
            let btn_w = (iw - 10.0) * 0.5;
            let start_r = [ix, btn_y, btn_w, 32.0];
            let reset_r = [ix + btn_w + 10.0, btn_y, btn_w, 32.0];
            let hov_s = in_rect(cursor, start_r);
            let hov_r = in_rect(cursor, reset_r);
            draw_glass_pill(
                ctx,
                start_r,
                10.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if running { 0.34 } else { 0.22 + if hov_s { 0.1 } else { 0.0 } },
                ],
                [accent[0], accent[1], accent[2], 0.50],
                0.8,
            );
            draw_text_centered(
                ctx,
                dwrite,
                if running { "Pause" } else { "Start" },
                start_r,
                12.0,
                600,
                pri,
            );
            hits.push(FlyoutHit {
                rect: start_r,
                kind: FlyoutHitKind::StartPause,
            });

            draw_glass_pill(
                ctx,
                reset_r,
                10.0,
                surface_fill(tokens, if hov_r { 0.16 } else { 0.09 }),
                line,
                0.7,
            );
            draw_text_centered(ctx, dwrite, "Reset", reset_r, 12.0, 500, pri);
            hits.push(FlyoutHit {
                rect: reset_r,
                kind: FlyoutHitKind::Reset,
            });

            if active_tab == FlyoutTab::Timer && body_h >= 135.0 {
                let py = btn_y + 42.0;
                let pw = (iw - 18.0) / 4.0;
                for (i, mins) in [1u64, 5, 15, 25].into_iter().enumerate() {
                    let pr = [ix + i as f32 * (pw + 6.0), py, pw, 26.0];
                    draw_glass_pill(ctx, pr, 8.0, soft, line, 0.6);
                    draw_text_centered(ctx, dwrite, &format!("{mins}m"), pr, 11.0, 500, sec);
                    hits.push(FlyoutHit {
                        rect: pr,
                        kind: FlyoutHitKind::PresetMins(mins),
                    });
                }
            }
        }
        FlyoutTab::Alarms => {
            let add_r = [ix, iy + ih - 30.0, iw, 28.0];
            draw_glass_pill(
                ctx,
                add_r,
                9.0,
                [accent[0], accent[1], accent[2], 0.20],
                [accent[0], accent[1], accent[2], 0.42],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "+ Add Alarm (+15 min)", add_r, 11.5, 600, pri);
            hits.push(FlyoutHit {
                rect: add_r,
                kind: FlyoutHitKind::AddQuickAlarm,
            });

            if alarms.is_empty() {
                draw_text_centered(
                    ctx,
                    dwrite,
                    "No alarms set",
                    [ix, body_y + 20.0, iw, 30.0],
                    12.0,
                    400,
                    sec,
                );
            } else {
                let mut ay = body_y;
                for (idx, a) in alarms.iter().take(4).enumerate() {
                    let row = [ix, ay, iw, 32.0];
                    draw_glass_pill(ctx, row, 9.0, soft, [0.0; 4], 0.0);
                    let time_str = format!("{:02}:{:02}", a.hour, a.minute);
                    draw_text(
                        ctx,
                        dwrite,
                        &time_str,
                        [ix + 10.0, ay + 6.0, 52.0, 20.0],
                        13.0,
                        600,
                        if a.enabled { pri } else { sec },
                        false,
                        false,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        &a.label,
                        [ix + 64.0, ay + 7.0, iw - 140.0, 18.0],
                        11.0,
                        400,
                        sec,
                        false,
                        false,
                    );
                    let tog_r = [ix + iw - 70.0, ay + 5.0, 40.0, 22.0];
                    draw_glass_pill(
                        ctx,
                        tog_r,
                        11.0,
                        if a.enabled {
                            [accent[0], accent[1], accent[2], 0.35]
                        } else {
                            surface_fill(tokens, 0.12)
                        },
                        [0.0; 4],
                        0.0,
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        if a.enabled { "On" } else { "Off" },
                        tog_r,
                        10.0,
                        600,
                        pri,
                    );
                    hits.push(FlyoutHit {
                        rect: tog_r,
                        kind: FlyoutHitKind::ToggleAlarm(idx),
                    });

                    let del_r = [ix + iw - 26.0, ay + 5.0, 20.0, 22.0];
                    draw_text_centered(ctx, dwrite, "×", del_r, 12.0, 600, sec);
                    hits.push(FlyoutHit {
                        rect: del_r,
                        kind: FlyoutHitKind::DeleteAlarm(idx),
                    });
                    ay += 37.0;
                }
            }
        }
    }
}

fn in_rect(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_flyout_suppresses_immediate_reopen_after_close() {
        let mut timers = DockTimerState {
            flyout_open: true,
            flyout_monitor_id: "DISPLAY1".into(),
            ..Default::default()
        };
        timers.close_flyout();

        assert!(!timers.flyout_open);
        assert!(timers.should_suppress_reopen("DISPLAY1"));
        assert!(!timers.should_suppress_reopen("DISPLAY2"));

        timers.closed_at = Some(Instant::now() - Duration::from_millis(320));
        assert!(!timers.should_suppress_reopen("DISPLAY1"));
    }
}
