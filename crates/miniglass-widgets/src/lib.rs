pub mod snap;

use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_BACK, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, SetForegroundWindow, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE,
};

use miniglass_core::{
    send_media_action, HardwareSnapshot, MediaAction, MediaSnapshot, MiniGlassConfig, MonitorInfo,
    ThemeTokens, WidgetKind,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    create_bitmap_from_rgba, draw_glass_pill, draw_progress_bar, draw_text, draw_text_centered,
    CompositionSurface, RenderDevice, WindowPlacement,
};

use crate::snap::snap_rect;

#[derive(Debug, Clone)]
enum WidgetHitAction {
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    TodoToggle(usize),
    TodoAdd,
    NoteFocus,
    CalcButton(String),
    TimerStartPause,
    TimerReset,
    TimerPreset(u64),
    CloseWidget,
    ResizeCorner,
}

#[derive(Debug, Clone)]
struct WidgetHit {
    rect: [f32; 4],
    action: WidgetHitAction,
}

#[derive(Debug, Clone)]
struct CalcState {
    display: String,
    acc: Option<f64>,
    pending_op: Option<char>,
    clear_next: bool,
}

impl Default for CalcState {
    fn default() -> Self {
        Self {
            display: "0".into(),
            acc: None,
            pending_op: None,
            clear_next: false,
        }
    }
}

impl CalcState {
    fn press(&mut self, btn: &str) {
        match btn {
            "C" => *self = Self::default(),
            "+" | "-" | "×" | "÷" => {
                self.eval_pending();
                self.acc = self.display.parse().ok();
                self.pending_op = btn.chars().next();
                self.clear_next = true;
            }
            "=" => {
                self.eval_pending();
                self.pending_op = None;
                self.acc = None;
                self.clear_next = true;
            }
            "." => {
                if self.clear_next {
                    self.display = "0.".into();
                    self.clear_next = false;
                } else if !self.display.contains('.') {
                    self.display.push('.');
                }
            }
            d if d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => {
                if self.clear_next || self.display == "0" {
                    self.display = d.to_string();
                    self.clear_next = false;
                } else if self.display.len() < 14 {
                    self.display.push_str(d);
                }
            }
            _ => {}
        }
    }

    fn eval_pending(&mut self) {
        if let (Some(a), Some(op), Ok(b)) = (self.acc, self.pending_op, self.display.parse::<f64>()) {
            let res = match op {
                '+' => a + b,
                '-' => a - b,
                '×' => a * b,
                '÷' => {
                    if b.abs() > 1e-12 {
                        a / b
                    } else {
                        0.0
                    }
                }
                _ => b,
            };
            self.display = if (res - res.round()).abs() < 1e-9 {
                format!("{}", res.round() as i64)
            } else {
                format!("{:.4}", res)
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            };
        }
    }
}

#[derive(Debug, Clone)]
struct TimerState {
    remaining_secs: f32,
    running: bool,
    is_stopwatch: bool,
    elapsed_secs: f32,
}

impl Default for TimerState {
    fn default() -> Self {
        Self {
            remaining_secs: 25.0 * 60.0,
            running: false,
            is_stopwatch: false,
            elapsed_secs: 0.0,
        }
    }
}

struct WidgetWindow {
    _id: String,
    surface: CompositionSurface,
    monitor: MonitorInfo,
    hits: Vec<WidgetHit>,
    dragging: bool,
    resizing: bool,
    drag_start_screen: [i32; 2],
    drag_start_rect: [i32; 4],
    album_art_bmp: Option<ID2D1Bitmap1>,
    last_album_sig: String,
    calc: CalcState,
    timer: TimerState,
}

pub struct WidgetsController {
    device: Arc<RenderDevice>,
    windows: HashMap<String, WidgetWindow>,
    pub focused_note_widget: Option<String>,
    pub config_dirty: bool,
}

impl WidgetsController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            windows: HashMap::new(),
            focused_note_widget: None,
            config_dirty: false,
        }
    }

    pub fn active_timer_badge(&self) -> Option<String> {
        for w in self.windows.values() {
            if w.timer.running {
                let s = if w.timer.is_stopwatch {
                    w.timer.elapsed_secs as u64
                } else {
                    w.timer.remaining_secs.ceil() as u64
                };
                return Some(format!("⏱ {:02}:{:02}", s / 60, s % 60));
            }
        }
        None
    }

    pub fn sync_widgets(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<()> {
        if !cfg.widgets.enabled || monitors.is_empty() {
            self.windows.clear();
            return Ok(());
        }

        let active_ids: std::collections::HashSet<String> = cfg
            .widgets
            .instances
            .iter()
            .filter(|i| i.visible)
            .map(|i| i.id.clone())
            .collect();

        self.windows.retain(|id, _| active_ids.contains(id));

        for inst in &cfg.widgets.instances {
            if !inst.visible {
                continue;
            }
            let mon = monitors
                .iter()
                .find(|m| m.id == inst.monitor_id)
                .unwrap_or(&monitors[0]);

            if let Some(existing) = self.windows.get_mut(&inst.id) {
                existing.monitor = mon.clone();
                if !existing.dragging && !existing.resizing {
                    let gx = mon.x + (inst.x as f32 * mon.scale_factor).round() as i32;
                    let gy = mon.y + (inst.y as f32 * mon.scale_factor).round() as i32;
                    let gw = (inst.width as f32 * mon.scale_factor).round() as i32;
                    let gh = (inst.height as f32 * mon.scale_factor).round() as i32;
                    let _ = existing.surface.set_bounds(gx, gy, gw, gh, mon.scale_factor);
                }
                continue;
            }

            let gx = mon.x + (inst.x as f32 * mon.scale_factor).round() as i32;
            let gy = mon.y + (inst.y as f32 * mon.scale_factor).round() as i32;
            let gw = (inst.width as f32 * mon.scale_factor).round() as i32;
            let gh = (inst.height as f32 * mon.scale_factor).round() as i32;

            let mut surface = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassWidgetWindow",
                &format!("MiniGlass Widget {}", inst.id),
                WindowPlacement {
                    x: gx,
                    y: gy,
                    width: gw,
                    height: gh,
                    topmost: false,
                    click_through: false,
                    no_activate: true,
                },
                mon.scale_factor,
                None,
            )?;
            surface.refresh_backdrop_blur(2);
            surface.show();

            self.windows.insert(
                inst.id.clone(),
                WidgetWindow {
                    _id: inst.id.clone(),
                    surface,
                    monitor: mon.clone(),
                    hits: Vec::new(),
                    dragging: false,
                    resizing: false,
                    drag_start_screen: [0, 0],
                    drag_start_rect: [inst.x, inst.y, inst.width, inst.height],
                    album_art_bmp: None,
                    last_album_sig: String::new(),
                    calc: CalcState::default(),
                    timer: TimerState::default(),
                },
            );
        }
        Ok(())
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.windows
            .values()
            .any(|w| w.surface.hwnd.0 as isize == hwnd_raw)
    }

    pub fn handle_char(&mut self, ch: char, cfg: &mut MiniGlassConfig) {
        if self.focused_note_widget.is_none() {
            return;
        }
        if !ch.is_control() || ch == '\r' || ch == '\n' {
            if ch == '\r' {
                cfg.widgets.quick_note.push('\n');
            } else {
                cfg.widgets.quick_note.push(ch);
            }
            self.config_dirty = true;
        }
    }

    pub fn handle_key(&mut self, vk: u16, cfg: &mut MiniGlassConfig) {
        if self.focused_note_widget.is_none() {
            return;
        }
        if vk == VK_BACK.0 {
            cfg.widgets.quick_note.pop();
            self.config_dirty = true;
        } else if vk == VK_ESCAPE.0 {
            self.focused_note_widget = None;
        }
    }

    pub fn handle_mouse(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
        cfg: &mut MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) {
        let Some((id, scale)) = self
            .windows
            .iter()
            .find(|(_, w)| w.surface.hwnd.0 as isize == hwnd_raw)
            .map(|(id, w)| (id.clone(), w.monitor.scale_factor))
        else {
            return;
        };

        let dip_x = x_px as f32 / scale.max(0.5);
        let dip_y = y_px as f32 / scale.max(0.5);

        if msg == WM_LBUTTONDOWN {
            let mut action_hit = None;
            let mut start_drag_or_resize = false;
            if let Some(win) = self.windows.get_mut(&id) {
                for h in win.hits.iter().rev() {
                    if dip_x >= h.rect[0]
                        && dip_x <= h.rect[0] + h.rect[2]
                        && dip_y >= h.rect[1]
                        && dip_y <= h.rect[1] + h.rect[3]
                    {
                        action_hit = Some(h.action.clone());
                        break;
                    }
                }
                if cfg.widgets.edit_mode {
                    if matches!(action_hit, Some(WidgetHitAction::ResizeCorner)) {
                        win.resizing = true;
                        start_drag_or_resize = true;
                    } else if action_hit.is_none() {
                        win.dragging = true;
                        start_drag_or_resize = true;
                    }
                    if start_drag_or_resize {
                        let mut pt = POINT::default();
                        unsafe {
                            let _ = GetCursorPos(&mut pt);
                            SetCapture(win.surface.hwnd);
                        }
                        win.drag_start_screen = [pt.x, pt.y];
                        if let Some(inst) = cfg.widgets.instances.iter().find(|i| i.id == id) {
                            win.drag_start_rect = [inst.x, inst.y, inst.width, inst.height];
                        }
                        return;
                    }
                }
            }
            if !matches!(action_hit, Some(WidgetHitAction::NoteFocus)) {
                self.focused_note_widget = None;
            }
            if let Some(act) = action_hit {
                self.apply_hit_action(&id, act, cfg);
            }
        } else if msg == WM_MOUSEMOVE {
            if let Some(win) = self.windows.get_mut(&id) {
                if win.dragging || win.resizing {
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                    let dx_dip = ((pt.x - win.drag_start_screen[0]) as f32 / scale).round() as i32;
                    let dy_dip = ((pt.y - win.drag_start_screen[1]) as f32 / scale).round() as i32;

                    if let Some(inst) = cfg.widgets.instances.iter_mut().find(|i| i.id == id) {
                        if win.dragging {
                            inst.x = win.drag_start_rect[0] + dx_dip;
                            inst.y = win.drag_start_rect[1] + dy_dip;
                        } else if win.resizing {
                            inst.width = (win.drag_start_rect[2] + dx_dip).max(180);
                            inst.height = (win.drag_start_rect[3] + dy_dip).max(120);
                        }
                        let gx = win.monitor.x + (inst.x as f32 * scale).round() as i32;
                        let gy = win.monitor.y + (inst.y as f32 * scale).round() as i32;
                        let gw = (inst.width as f32 * scale).round() as i32;
                        let gh = (inst.height as f32 * scale).round() as i32;
                        let _ = win.surface.set_bounds(gx, gy, gw, gh, scale);
                        self.config_dirty = true;
                    }
                }
            }
        } else if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
            let siblings: Vec<(i32, i32, i32, i32)> = cfg
                .widgets
                .instances
                .iter()
                .filter(|i| i.id != id && i.visible)
                .map(|i| (i.x, i.y, i.width, i.height))
                .collect();

            if let Some(win) = self.windows.get_mut(&id) {
                if win.dragging || win.resizing {
                    if msg == WM_LBUTTONUP {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    if let Some(inst) = cfg.widgets.instances.iter_mut().find(|i| i.id == id) {
                        // Detect if dragged onto another monitor
                        let center_gx = win.monitor.x
                            + ((inst.x + inst.width / 2) as f32 * scale).round() as i32;
                        let center_gy = win.monitor.y
                            + ((inst.y + inst.height / 2) as f32 * scale).round() as i32;
                        if let Some(target_mon) = monitors.iter().find(|m| m.contains_point(center_gx, center_gy)) {
                            if target_mon.id != win.monitor.id {
                                let abs_x = win.monitor.x + (inst.x as f32 * scale).round() as i32;
                                let abs_y = win.monitor.y + (inst.y as f32 * scale).round() as i32;
                                inst.monitor_id = target_mon.id.clone();
                                inst.x = ((abs_x - target_mon.x) as f32 / target_mon.scale_factor).round() as i32;
                                inst.y = ((abs_y - target_mon.y) as f32 / target_mon.scale_factor).round() as i32;
                                win.monitor = target_mon.clone();
                            }
                        }

                        let (sx, sy, sw, sh) = snap_rect(
                            inst.x,
                            inst.y,
                            inst.width,
                            inst.height,
                            cfg.widgets.grid_size,
                            cfg.widgets.snap_enabled,
                            &siblings,
                        );
                        inst.x = sx;
                        inst.y = sy;
                        inst.width = sw;
                        inst.height = sh;
                        let cur_scale = win.monitor.scale_factor;
                        let gx = win.monitor.x + (sx as f32 * cur_scale).round() as i32;
                        let gy = win.monitor.y + (sy as f32 * cur_scale).round() as i32;
                        let gw = (sw as f32 * cur_scale).round() as i32;
                        let gh = (sh as f32 * cur_scale).round() as i32;
                        let _ = win.surface.set_bounds(gx, gy, gw, gh, cur_scale);
                        win.surface.refresh_backdrop_blur(2);
                        self.config_dirty = true;
                    }
                }
                win.dragging = false;
                win.resizing = false;
            }
        }
    }

    fn apply_hit_action(
        &mut self,
        widget_id: &str,
        action: WidgetHitAction,
        cfg: &mut MiniGlassConfig,
    ) {
        match action {
            WidgetHitAction::MediaPrev => {
                send_media_action(MediaAction::Previous);
            }
            WidgetHitAction::MediaPlayPause => {
                send_media_action(MediaAction::PlayPause);
            }
            WidgetHitAction::MediaNext => {
                send_media_action(MediaAction::Next);
            }
            WidgetHitAction::TodoToggle(idx) => {
                if let Some(todo) = cfg.widgets.todos.get_mut(idx) {
                    todo.done = !todo.done;
                    self.config_dirty = true;
                }
            }
            WidgetHitAction::TodoAdd => {
                let text = cfg
                    .widgets
                    .quick_note
                    .lines()
                    .last()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let item_text = if text.is_empty() {
                    format!("Task {}", cfg.widgets.todos.len() + 1)
                } else {
                    text
                };
                cfg.widgets.todos.push(miniglass_core::config::TodoItem {
                    id: format!("t-{}", cfg.widgets.todos.len() + 1),
                    text: item_text,
                    done: false,
                });
                self.config_dirty = true;
            }
            WidgetHitAction::NoteFocus => {
                self.focused_note_widget = Some(widget_id.to_string());
                if let Some(w) = self.windows.get(widget_id) {
                    unsafe {
                        let _ = SetForegroundWindow(w.surface.hwnd);
                    }
                }
            }
            WidgetHitAction::CalcButton(lbl) => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.calc.press(&lbl);
                }
            }
            WidgetHitAction::TimerStartPause => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.timer.running = !w.timer.running;
                }
            }
            WidgetHitAction::TimerReset => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.timer.running = false;
                    w.timer.elapsed_secs = 0.0;
                    w.timer.remaining_secs = 25.0 * 60.0;
                }
            }
            WidgetHitAction::TimerPreset(mins) => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.timer.running = true;
                    w.timer.is_stopwatch = mins == 0;
                    w.timer.elapsed_secs = 0.0;
                    w.timer.remaining_secs = (mins * 60) as f32;
                }
            }
            WidgetHitAction::CloseWidget => {
                cfg.widgets.instances.retain(|i| i.id != widget_id);
                self.windows.remove(widget_id);
                self.config_dirty = true;
            }
            WidgetHitAction::ResizeCorner => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        global_tokens: &ThemeTokens,
        accent: [f32; 4],
        hw: &HardwareSnapshot,
        media: &MediaSnapshot,
        dt: f32,
        time_sec: f32,
    ) -> Result<bool> {
        if !cfg.widgets.enabled {
            return Ok(false);
        }

        let mut any_animating = false;
        let edit_mode = cfg.widgets.edit_mode;

        for inst in &cfg.widgets.instances {
            if !inst.visible {
                continue;
            }
            let Some(win) = self.windows.get_mut(&inst.id) else {
                continue;
            };

            if win.timer.running {
                any_animating = true;
                if win.timer.is_stopwatch {
                    win.timer.elapsed_secs += dt;
                } else {
                    win.timer.remaining_secs = (win.timer.remaining_secs - dt).max(0.0);
                    if win.timer.remaining_secs <= 0.0 {
                        win.timer.running = false;
                    }
                }
            }

            let tokens = inst
                .theme_override
                .map(ThemeTokens::from_preset)
                .unwrap_or_else(|| global_tokens.clone());

            let sw = win.surface.width as f32;
            let sh = win.surface.height as f32;
            let pad = 10.0 * win.monitor.scale_factor;
            let glass = make_glass_uniforms_from_theme(
                &tokens,
                accent,
                sw,
                sh,
                [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
                (tokens.corner_radius * win.monitor.scale_factor).min((sw - pad * 2.0).min(sh - pad * 2.0) * 0.45),
                time_sec,
                if edit_mode { 0.4 } else { 0.0 },
                [sw * 0.5, sh * 0.5],
            );

            // Decode SMTC album art if changed
            if inst.kind == WidgetKind::MediaPlayer {
                let thumb_len = media.thumbnail_bytes.as_ref().map(|b| b.len()).unwrap_or(0);
                let sig = format!("{}:{}:{}", media.title, media.artist, thumb_len);
                if sig != win.last_album_sig {
                    win.last_album_sig = sig;
                    win.album_art_bmp = media.thumbnail_bytes.as_ref().and_then(|bytes| {
                        let img = image::load_from_memory(bytes).ok()?.to_rgba8();
                        let (aw, ah) = img.dimensions();
                        create_bitmap_from_rgba(&win.surface.d2d_ctx, aw, ah, img.as_raw())
                    });
                }
            }

            let dwrite = win.surface.device.dwrite_factory.clone();
            let hits = &mut win.hits;
            hits.clear();
            let todos = &cfg.widgets.todos;
            let note = &cfg.widgets.quick_note;
            let note_focused = self.focused_note_widget.as_deref() == Some(inst.id.as_str());
            let calc = &win.calc;
            let timer = &win.timer;
            let album_bmp = win.album_art_bmp.as_ref();

            win.surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
                let text_pri = tokens.text_primary;
                let text_sec = tokens.text_secondary;

                match inst.kind {
                    WidgetKind::MediaPlayer => {
                        // Album art rounded square on left
                        let art_r = [16.0, 16.0, 96.0, 96.0];
                        if let Some(bmp) = album_bmp {
                            unsafe {
                                ctx.DrawBitmap(
                                    bmp,
                                    Some(&windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                                        left: art_r[0],
                                        top: art_r[1],
                                        right: art_r[0] + art_r[2],
                                        bottom: art_r[1] + art_r[3],
                                    }),
                                    1.0,
                                    windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR,
                                    None,
                                    None,
                                );
                            }
                            draw_glass_pill(ctx, art_r, 14.0, [0.0; 4], [1.0, 1.0, 1.0, 0.25], 1.2);
                        } else {
                            draw_glass_pill(ctx, art_r, 14.0, [accent[0], accent[1], accent[2], 0.22], tokens.specular, 1.0);
                            draw_text_centered(ctx, &dwrite, "♫", art_r, 32.0, 600, text_pri);
                        }

                        let tx = 126.0;
                        let tw = (dip_w - tx - 18.0).max(80.0);
                        let title = if media.active && !media.title.is_empty() {
                            media.title.as_str()
                        } else {
                            "No Media Playing"
                        };
                        let artist = if media.active && !media.artist.is_empty() {
                            media.artist.as_str()
                        } else {
                            "Play Spotify, YouTube, or any audio"
                        };
                        draw_text(ctx, &dwrite, title, [tx, 18.0, tw, 22.0], 15.0, 600, text_pri, false, false);
                        draw_text(ctx, &dwrite, artist, [tx, 41.0, tw, 18.0], 12.0, 400, text_sec, false, false);
                        draw_progress_bar(ctx, [tx, 68.0, tw, 5.0], media.progress(), [1.0, 1.0, 1.0, 0.14], accent);

                        let prev_r = [tx, 84.0, 38.0, 32.0];
                        let play_r = [tx + 46.0, 82.0, 42.0, 36.0];
                        let next_r = [tx + 96.0, 84.0, 38.0, 32.0];
                        draw_glass_pill(ctx, prev_r, 10.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.14], 1.0);
                        draw_glass_pill(ctx, play_r, 12.0, [accent[0], accent[1], accent[2], 0.28], accent, 1.1);
                        draw_glass_pill(ctx, next_r, 10.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.14], 1.0);
                        draw_text_centered(ctx, &dwrite, "⏮", prev_r, 14.0, 500, text_pri);
                        draw_text_centered(ctx, &dwrite, if media.is_playing { "⏸" } else { "▶" }, play_r, 16.0, 600, text_pri);
                        draw_text_centered(ctx, &dwrite, "⏭", next_r, 14.0, 500, text_pri);

                        hits.push(WidgetHit { rect: prev_r, action: WidgetHitAction::MediaPrev });
                        hits.push(WidgetHit { rect: play_r, action: WidgetHitAction::MediaPlayPause });
                        hits.push(WidgetHit { rect: next_r, action: WidgetHitAction::MediaNext });
                    }
                    WidgetKind::ClockCalendar => {
                        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                        let clock_s = format!("{:02}:{:02}", st.wHour, st.wMinute);
                        let date_s = format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay);
                        draw_text(ctx, &dwrite, &clock_s, [20.0, 16.0, dip_w - 40.0, 44.0], 36.0, 600, text_pri, false, false);
                        draw_text(ctx, &dwrite, &date_s, [22.0, 62.0, dip_w - 40.0, 20.0], 13.0, 500, accent, false, false);

                        // Compact 7-column calendar grid
                        let days = ["M", "T", "W", "T", "F", "S", "S"];
                        let cell_w = (dip_w - 36.0) / 7.0;
                        for (i, d) in days.iter().enumerate() {
                            draw_text_centered(ctx, &dwrite, d, [18.0 + i as f32 * cell_w, 92.0, cell_w, 20.0], 11.0, 600, text_sec);
                        }
                        let dim = days_in_month(st.wYear as i32, st.wMonth as u32);
                        let first_wd = weekday_mon0(st.wYear as i32, st.wMonth as i32, 1);
                        for d in 1..=dim {
                            let idx = first_wd + (d - 1) as usize;
                            let col = idx % 7;
                            let row = idx / 7;
                            let cx = 18.0 + col as f32 * cell_w;
                            let cy = 116.0 + row as f32 * 30.0;
                            let cr = [cx + 2.0, cy + 2.0, cell_w - 4.0, 26.0];
                            if d == st.wDay as u32 {
                                draw_glass_pill(ctx, cr, 8.0, [accent[0], accent[1], accent[2], 0.35], accent, 1.0);
                            }
                            draw_text_centered(ctx, &dwrite, &d.to_string(), cr, 12.0, if d == st.wDay as u32 { 600 } else { 400 }, text_pri);
                        }
                    }
                    WidgetKind::TodoNotes => {
                        draw_text(ctx, &dwrite, "To-Dos & Notes", [18.0, 16.0, dip_w - 72.0, 22.0], 15.0, 600, text_pri, false, false);
                        let add_r = [dip_w - 44.0, 14.0, 28.0, 24.0];
                        draw_glass_pill(ctx, add_r, 8.0, [accent[0], accent[1], accent[2], 0.24], accent, 1.0);
                        draw_text_centered(ctx, &dwrite, "+", add_r, 14.0, 600, text_pri);
                        hits.push(WidgetHit { rect: add_r, action: WidgetHitAction::TodoAdd });

                        let mut ty = 48.0;
                        for (i, t) in todos.iter().take(5).enumerate() {
                            let row = [16.0, ty, dip_w - 32.0, 30.0];
                            draw_glass_pill(ctx, row, 9.0, [1.0, 1.0, 1.0, 0.06], [1.0, 1.0, 1.0, 0.12], 1.0);
                            let check = if t.done { "☑" } else { "☐" };
                            draw_text(ctx, &dwrite, &format!("{check}  {}", t.text), [row[0] + 10.0, row[1] + 5.0, row[2] - 20.0, 20.0], 12.5, 400, if t.done { text_sec } else { text_pri }, false, false);
                            hits.push(WidgetHit { rect: row, action: WidgetHitAction::TodoToggle(i) });
                            ty += 36.0;
                        }
                        let note_r = [16.0, (ty + 8.0).min(dip_h - 86.0), dip_w - 32.0, (dip_h - ty - 24.0).max(52.0)];
                        draw_glass_pill(
                            ctx,
                            note_r,
                            12.0,
                            [1.0, 1.0, 1.0, if note_focused { 0.10 } else { 0.05 }],
                            if note_focused { accent } else { [1.0, 1.0, 1.0, 0.12] },
                            if note_focused { 1.3 } else { 1.0 },
                        );
                        let note_display = if note_focused {
                            format!("{note}|")
                        } else {
                            note.clone()
                        };
                        draw_text(ctx, &dwrite, &note_display, [note_r[0] + 10.0, note_r[1] + 8.0, note_r[2] - 20.0, note_r[3] - 16.0], 12.0, 400, if note_focused { text_pri } else { text_sec }, false, true);
                        hits.push(WidgetHit { rect: note_r, action: WidgetHitAction::NoteFocus });
                    }
                    WidgetKind::Calculator => {
                        let disp = [16.0, 16.0, dip_w - 32.0, 52.0];
                        draw_glass_pill(ctx, disp, 14.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.16], 1.0);
                        draw_text(ctx, &dwrite, &calc.display, [disp[0] + 12.0, disp[1] + 12.0, disp[2] - 24.0, 30.0], 24.0, 600, text_pri, true, false);
                        let keys = [
                            ["7", "8", "9", "÷"],
                            ["4", "5", "6", "×"],
                            ["1", "2", "3", "-"],
                            ["C", "0", "=", "+"],
                        ];
                        let bw = (dip_w - 32.0 - 24.0) / 4.0;
                        let bh = (dip_h - 86.0 - 24.0) / 4.0;
                        for (r_idx, row) in keys.iter().enumerate() {
                            for (c_idx, lbl) in row.iter().enumerate() {
                                let kr = [16.0 + c_idx as f32 * (bw + 8.0), 80.0 + r_idx as f32 * (bh + 8.0), bw, bh];
                                let is_op = matches!(*lbl, "÷" | "×" | "-" | "+" | "=");
                                draw_glass_pill(
                                    ctx,
                                    kr,
                                    11.0,
                                    if is_op { [accent[0], accent[1], accent[2], 0.25] } else { [1.0, 1.0, 1.0, 0.08] },
                                    [1.0, 1.0, 1.0, 0.16],
                                    1.0,
                                );
                                draw_text_centered(ctx, &dwrite, lbl, kr, 16.0, 600, text_pri);
                                hits.push(WidgetHit { rect: kr, action: WidgetHitAction::CalcButton((*lbl).into()) });
                            }
                        }
                    }
                    WidgetKind::AlarmStopwatch => {
                        draw_text(ctx, &dwrite, if timer.is_stopwatch { "Stopwatch" } else { "Focus Timer" }, [18.0, 16.0, dip_w - 36.0, 22.0], 14.0, 600, text_sec, false, false);
                        let secs = if timer.is_stopwatch { timer.elapsed_secs as u64 } else { timer.remaining_secs.ceil() as u64 };
                        draw_text_centered(ctx, &dwrite, &format!("{:02}:{:02}", secs / 60, secs % 60), [16.0, 44.0, dip_w - 32.0, 56.0], 38.0, 600, text_pri);
                        let b1 = [18.0, 114.0, (dip_w - 44.0) * 0.5, 36.0];
                        let b2 = [26.0 + b1[2], 114.0, b1[2], 36.0];
                        draw_glass_pill(ctx, b1, 11.0, [accent[0], accent[1], accent[2], 0.26], accent, 1.0);
                        draw_glass_pill(ctx, b2, 11.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.16], 1.0);
                        draw_text_centered(ctx, &dwrite, if timer.running { "Pause" } else { "Start" }, b1, 13.0, 600, text_pri);
                        draw_text_centered(ctx, &dwrite, "Reset", b2, 13.0, 500, text_pri);
                        hits.push(WidgetHit { rect: b1, action: WidgetHitAction::TimerStartPause });
                        hits.push(WidgetHit { rect: b2, action: WidgetHitAction::TimerReset });

                        let p1 = [18.0, 160.0, 74.0, 32.0];
                        let p2 = [100.0, 160.0, 74.0, 32.0];
                        let p3 = [182.0, 160.0, (dip_w - 200.0).max(70.0), 32.0];
                        draw_glass_pill(ctx, p1, 9.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.14], 1.0);
                        draw_glass_pill(ctx, p2, 9.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.14], 1.0);
                        draw_glass_pill(ctx, p3, 9.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.14], 1.0);
                        draw_text_centered(ctx, &dwrite, "25m", p1, 12.0, 500, text_pri);
                        draw_text_centered(ctx, &dwrite, "5m", p2, 12.0, 500, text_pri);
                        draw_text_centered(ctx, &dwrite, "Stopwatch", p3, 12.0, 500, text_pri);
                        hits.push(WidgetHit { rect: p1, action: WidgetHitAction::TimerPreset(25) });
                        hits.push(WidgetHit { rect: p2, action: WidgetHitAction::TimerPreset(5) });
                        hits.push(WidgetHit { rect: p3, action: WidgetHitAction::TimerPreset(0) });
                    }
                    WidgetKind::SystemMonitor => {
                        draw_text(ctx, &dwrite, "System Telemetry", [18.0, 16.0, dip_w - 36.0, 22.0], 14.5, 600, text_pri, false, false);
                        let rows = [
                            ("CPU", hw.cpu_percent, format!("{:.0}%", hw.cpu_percent)),
                            ("RAM", hw.ram_percent, format!("{:.1}/{:.0} GB", hw.ram_used_gb, hw.ram_total_gb)),
                            ("GPU", hw.gpu_percent.unwrap_or(0.0), match (hw.gpu_percent, hw.gpu_temp_c) {
                                (Some(g), Some(t)) => format!("{:.0}% · {}°C", g, t),
                                _ => "N/A".into(),
                            }),
                            ("Disk", hw.disk_percent, format!("{:.0}% · {:.0} KB/s", hw.disk_percent, hw.net_kb_per_sec)),
                        ];
                        let mut ry = 48.0;
                        for (lbl, pct, val) in rows {
                            draw_text(ctx, &dwrite, lbl, [18.0, ry, 54.0, 18.0], 12.0, 600, text_sec, false, false);
                            draw_text(ctx, &dwrite, &val, [74.0, ry, dip_w - 92.0, 18.0], 12.0, 500, text_pri, true, false);
                            draw_progress_bar(ctx, [18.0, ry + 20.0, dip_w - 36.0, 6.0], pct / 100.0, [1.0, 1.0, 1.0, 0.12], accent);
                            ry += 38.0;
                        }
                    }
                }

                // Edit mode overlay: drag border + close badge + resize handle
                if edit_mode {
                    draw_glass_pill(ctx, [4.0, 4.0, dip_w - 8.0, dip_h - 8.0], tokens.corner_radius, [0.0; 4], accent, 1.8);
                    let close_r = [dip_w - 34.0, 10.0, 24.0, 24.0];
                    draw_glass_pill(ctx, close_r, 8.0, [0.9, 0.25, 0.3, 0.75], [1.0, 1.0, 1.0, 0.4], 1.0);
                    draw_text_centered(ctx, &dwrite, "✕", close_r, 12.0, 600, [1.0; 4]);
                    hits.push(WidgetHit { rect: close_r, action: WidgetHitAction::CloseWidget });

                    let res_r = [dip_w - 26.0, dip_h - 26.0, 20.0, 20.0];
                    draw_glass_pill(ctx, res_r, 6.0, [accent[0], accent[1], accent[2], 0.55], [1.0; 4], 1.0);
                    hits.push(WidgetHit { rect: res_r, action: WidgetHitAction::ResizeCorner });
                }
            })?;
        }

        Ok(any_animating)
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's algorithm returning Monday=0..Sunday=6
fn weekday_mon0(mut y: i32, m: i32, d: i32) -> usize {
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    let sun0 = (y + y / 4 - y / 100 + y / 400 + t[(m - 1).clamp(0, 11) as usize] + d) % 7;
    ((sun0 + 6) % 7) as usize
}
