mod chrome;
pub mod context_menu;
pub mod snap;
mod state;
mod widgets;

pub use state::WidgetEvent;

use anyhow::Result;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_BACK, VK_ESCAPE, VK_RETURN, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONUP,
};

use miniglass_core::{
    seek_media_position, send_media_action, BatterySnapshot, HardwareSnapshot, MediaAction,
    MediaSnapshot, MiniGlassConfig, MonitorInfo, ThemeTokens, WidgetInstanceConfig, WidgetKind,
};
use miniglass_render::{
    create_bitmap_from_rgba, CompositionSurface, GlassMenuTheme, RenderDevice, SharedBackdrop,
    WindowPlacement,
};

use crate::chrome::make_widget_glass_uniform;
use crate::context_menu::{show_widget_context_menu, WidgetContextChoice};
use crate::snap::snap_rect;
use crate::state::{
    adjust_widget_timer_secs, next_todo_id, resolve_deadline_value, CalcState, TimerState,
    TodoInputFocus, TodoRenderState, TodoTab, WidgetHit, WidgetHitAction,
};
use crate::widgets::draw_widget_d2d;

const MAX_QUICK_NOTE_CHARS: usize = 16_384;
const MAX_TODOS_COUNT: usize = 500;
const MAX_THUMBNAIL_DIM: u32 = 2048;

fn compute_artwork_sig(title: &str, artist: &str, thumb: Option<&[u8]>) -> String {
    let (len, hash) = match thumb {
        Some(bytes) => {
            let mut h = DefaultHasher::new();
            bytes.hash(&mut h);
            (bytes.len(), h.finish())
        }
        None => (0, 0),
    };
    format!("{title}:{artist}:{len}:{hash:016x}")
}

fn decode_bounded_thumbnail(bytes: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_THUMBNAIL_DIM);
    limits.max_image_height = Some(MAX_THUMBNAIL_DIM);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.to_rgba8())
}

struct WidgetWindow {
    _id: String,
    surface: CompositionSurface,
    monitor: MonitorInfo,
    hits: Vec<WidgetHit>,
    cursor_local: Option<[f32; 2]>,
    dragging: bool,
    resizing: bool,
    drag_start_screen: [i32; 2],
    drag_start_rect: [i32; 4],
    seeking_media: Option<(f32, f32, f64)>,
    seek_preview_sec: Option<f64>,
    last_live_seek_sec: f64,
    album_art_bmp: Option<ID2D1Bitmap1>,
    last_album_sig: String,
    calc: CalcState,
    timer: TimerState,
    todo_tab: TodoTab,
    todo_draft_text: String,
    todo_draft_deadline: Option<String>,
    todo_custom_deadline_buf: String,
    todo_edit_text: String,
    todo_edit_deadline: Option<String>,
    todo_edit_deadline_buf: String,
    todo_scroll_y: f32,
    todo_max_scroll_y: f32,
    backdrop_version: u64,
    last_render_hash: u64,
    force_redraw: bool,
}

pub struct WidgetsController {
    device: Arc<RenderDevice>,
    windows: HashMap<String, WidgetWindow>,
    focused_text_widget: Option<(String, TodoInputFocus)>,
    pub config_dirty: bool,
    last_edit_mode: bool,
    last_accent: [f32; 4],
    audio_spectrum: [f32; 16],
    focus_dimming: bool,
    pending_events: Vec<WidgetEvent>,
    cached_backdrops: Vec<(MonitorInfo, SharedBackdrop)>,
}

/// Returns the opacity multiplier applied to a widget during Focus Mode.
/// Time-related primary widgets stay full opacity while secondary widgets dim smoothly.
pub fn focus_opacity_multiplier(kind: WidgetKind, focus_dimming: bool) -> f32 {
    if !focus_dimming {
        return 1.0;
    }
    match kind {
        WidgetKind::ClockCalendar | WidgetKind::AlarmStopwatch => 1.0,
        WidgetKind::MediaPlayer
        | WidgetKind::TodoNotes
        | WidgetKind::Calculator
        | WidgetKind::SystemMonitor
        | WidgetKind::Battery => 0.42,
    }
}

impl WidgetsController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            windows: HashMap::new(),
            focused_text_widget: None,
            config_dirty: false,
            last_edit_mode: false,
            last_accent: [0.42, 0.72, 1.0, 1.0],
            audio_spectrum: [0.0; 16],
            focus_dimming: false,
            pending_events: Vec::new(),
            cached_backdrops: Vec::new(),
        }
    }

    pub fn set_audio_spectrum(&mut self, bands: &[f32; 16]) {
        for (dst, &src) in self.audio_spectrum.iter_mut().zip(bands.iter()) {
            *dst = if src.is_finite() {
                src.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
    }

    pub fn audio_spectrum(&self) -> &[f32; 16] {
        &self.audio_spectrum
    }

    pub fn set_focus_dimming(&mut self, active: bool) {
        if self.focus_dimming != active {
            self.focus_dimming = active;
            for w in self.windows.values_mut() {
                w.force_redraw = true;
            }
        }
    }

    pub fn focus_dimming(&self) -> bool {
        self.focus_dimming
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.device = device;
        self.windows.clear();
        self.cached_backdrops.clear();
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

    pub fn take_events(&mut self) -> Vec<WidgetEvent> {
        std::mem::take(&mut self.pending_events)
    }

    pub fn refresh_all_backdrops(&mut self) {
        for w in self.windows.values_mut() {
            if w.dragging || w.resizing {
                continue;
            }
            w.surface.refresh_backdrop_blur(2);
            w.backdrop_version = w.backdrop_version.wrapping_add(1);
            w.force_redraw = true;
        }
    }

    pub fn collect_overlay_hwnds(&self, out: &mut Vec<HWND>) {
        for w in self.windows.values() {
            out.push(w.surface.hwnd);
        }
    }

    pub fn apply_shared_backdrop(&mut self, backdrop: &SharedBackdrop) {
        for w in self.windows.values_mut() {
            if w.dragging || w.resizing {
                continue;
            }
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(w.surface.hwnd, &mut rect).is_ok() } {
                w.surface.set_shared_backdrop(
                    backdrop,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                );
                w.backdrop_version = w.backdrop_version.wrapping_add(1);
                w.force_redraw = true;
            }
        }
    }

    pub fn apply_monitor_backdrops(&mut self, backdrops: &[(MonitorInfo, SharedBackdrop)]) {
        self.cached_backdrops = backdrops.to_vec();
        if backdrops.is_empty() {
            return;
        }
        for w in self.windows.values_mut() {
            if w.dragging || w.resizing {
                continue;
            }
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(w.surface.hwnd, &mut rect).is_ok() } {
                let rw = rect.right - rect.left;
                let rh = rect.bottom - rect.top;
                let Some((_, bd)) = backdrops
                    .iter()
                    .find(|(m, _)| m.id == w.monitor.id)
                    .or_else(|| {
                        let cx = rect.left + rw / 2;
                        let cy = rect.top + rh / 2;
                        backdrops.iter().find(|(m, _)| m.contains_point(cx, cy))
                    })
                    .or_else(|| backdrops.first())
                else {
                    continue;
                };
                w.surface.set_shared_backdrop(bd, rect.left, rect.top, rw, rh);
                w.backdrop_version = w.backdrop_version.wrapping_add(1);
                w.force_redraw = true;
            }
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
                return Some(format!("{:02}:{:02}", s / 60, s % 60));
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

            let (cx, cy, cw, ch) = clamp_widget_dip(inst.x, inst.y, inst.width, inst.height, mon);
            let gx = mon.x + (cx as f32 * mon.scale_factor).round() as i32;
            let gy = mon.y + (cy as f32 * mon.scale_factor).round() as i32;
            let gw = (cw as f32 * mon.scale_factor).round() as i32;
            let gh = (ch as f32 * mon.scale_factor).round() as i32;

            if let Some(existing) = self.windows.get_mut(&inst.id) {
                existing.monitor = mon.clone();
                if !existing.dragging && !existing.resizing {
                    if existing
                        .surface
                        .set_bounds(gx, gy, gw, gh, mon.scale_factor)
                        .is_ok()
                    {
                        existing.force_redraw = true;
                    }
                    if let Some(bd) = Self::backdrop_for_rect(&self.cached_backdrops, gx, gy, gw, gh)
                    {
                        existing.surface.set_shared_backdrop(bd, gx, gy, gw, gh);
                        existing.backdrop_version = existing.backdrop_version.wrapping_add(1);
                        existing.force_redraw = true;
                    }
                }
                if cfg.widgets.edit_mode {
                    existing.surface.set_topmost(true);
                } else {
                    existing.surface.set_topmost(false);
                    existing.surface.send_to_bottom();
                }
                continue;
            }

            let mut surface = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassWidgetWindow",
                &format!("MiniGlass Widget {}", inst.id),
                WindowPlacement {
                    x: gx,
                    y: gy,
                    width: gw,
                    height: gh,
                    topmost: cfg.widgets.edit_mode,
                    click_through: false,
                    no_activate: true,
                },
                mon.scale_factor,
                None,
            )?;
            if let Some(bd) = Self::backdrop_for_rect(&self.cached_backdrops, gx, gy, gw, gh) {
                surface.set_shared_backdrop(bd, gx, gy, gw, gh);
            } else {
                surface.refresh_backdrop_blur(2);
            }
            surface.show();
            if !cfg.widgets.edit_mode {
                surface.send_to_bottom();
            }

            self.windows.insert(
                inst.id.clone(),
                WidgetWindow {
                    _id: inst.id.clone(),
                    surface,
                    monitor: mon.clone(),
                    hits: Vec::new(),
                    cursor_local: None,
                    dragging: false,
                    resizing: false,
                    drag_start_screen: [0, 0],
                    drag_start_rect: [cx, cy, cw, ch],
                    seeking_media: None,
                    seek_preview_sec: None,
                    last_live_seek_sec: 0.0,
                    album_art_bmp: None,
                    last_album_sig: String::new(),
                    calc: CalcState::default(),
                    timer: TimerState::default(),
                    todo_tab: TodoTab::Tasks,
                    todo_draft_text: String::new(),
                    todo_draft_deadline: None,
                    todo_custom_deadline_buf: String::new(),
                    todo_edit_text: String::new(),
                    todo_edit_deadline: None,
                    todo_edit_deadline_buf: String::new(),
                    todo_scroll_y: 0.0,
                    todo_max_scroll_y: 0.0,
                    backdrop_version: 0,
                    last_render_hash: 0,
                    force_redraw: true,
                },
            );
        }
        self.last_edit_mode = cfg.widgets.edit_mode;
        Ok(())
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.windows
            .values()
            .any(|w| w.surface.hwnd.0 as isize == hwnd_raw)
    }

    fn set_text_focus(&mut self, widget_id: &str, focus: TodoInputFocus) {
        self.focused_text_widget = Some((widget_id.to_string(), focus));
        if let Some(win) = self.windows.get_mut(widget_id) {
            win.surface.focus_for_text_input();
            win.force_redraw = true;
        }
    }

    fn clear_text_focus(&mut self, cfg: &MiniGlassConfig) {
        if let Some((id, _)) = self.focused_text_widget.take() {
            if let Some(win) = self.windows.get_mut(&id) {
                win.surface.restore_no_activate();
                win.force_redraw = true;
                if !cfg.widgets.edit_mode {
                    win.surface.set_topmost(false);
                    win.surface.send_to_bottom();
                }
            }
        }
    }

    fn focused_for_widget(&self, widget_id: &str) -> TodoInputFocus {
        self.focused_text_widget
            .as_ref()
            .filter(|(id, _)| id == widget_id)
            .map(|(_, f)| *f)
            .unwrap_or(TodoInputFocus::None)
    }

    fn commit_draft_todo(&mut self, widget_id: &str, cfg: &mut MiniGlassConfig) -> bool {
        let Some(win) = self.windows.get_mut(widget_id) else {
            return false;
        };
        let text = win.todo_draft_text.trim().to_string();
        if text.is_empty() {
            return false;
        }
        if cfg.widgets.todos.len() >= MAX_TODOS_COUNT {
            return false;
        }
        let deadline = resolve_deadline_value(
            win.todo_draft_deadline.as_deref(),
            &win.todo_custom_deadline_buf,
        );
        cfg.widgets.todos.push(miniglass_core::config::TodoItem {
            id: next_todo_id(&cfg.widgets.todos),
            text,
            done: false,
            deadline,
        });
        win.todo_draft_text.clear();
        win.todo_draft_deadline = None;
        win.todo_custom_deadline_buf.clear();
        win.force_redraw = true;
        self.config_dirty = true;
        true
    }

    fn commit_edit_todo(&mut self, widget_id: &str, idx: usize, cfg: &mut MiniGlassConfig) {
        if let Some(win) = self.windows.get_mut(widget_id) {
            let trimmed = win.todo_edit_text.trim().to_string();
            if !trimmed.is_empty() {
                if let Some(todo) = cfg.widgets.todos.get_mut(idx) {
                    todo.text = trimmed;
                    todo.deadline = resolve_deadline_value(
                        win.todo_edit_deadline.as_deref(),
                        &win.todo_edit_deadline_buf,
                    );
                    self.config_dirty = true;
                }
            }
            win.todo_edit_text.clear();
            win.todo_edit_deadline = None;
            win.todo_edit_deadline_buf.clear();
            win.force_redraw = true;
        }
        self.clear_text_focus(cfg);
    }

    pub fn handle_mouse_wheel(&mut self, hwnd_raw: isize, wheel_delta: i16, cfg: &MiniGlassConfig) {
        for (id, win) in &mut self.windows {
            if win.surface.hwnd.0 as isize != hwnd_raw {
                continue;
            }
            let kind = cfg
                .widgets
                .instances
                .iter()
                .find(|i| &i.id == id)
                .map(|i| i.kind);
            match kind {
                Some(WidgetKind::TodoNotes) if win.todo_tab == TodoTab::Tasks => {
                    let step = -(wheel_delta as f32 / 120.0) * 34.0;
                    let next = (win.todo_scroll_y + step).clamp(0.0, win.todo_max_scroll_y);
                    if (next - win.todo_scroll_y).abs() > 0.1 {
                        win.todo_scroll_y = next;
                        win.force_redraw = true;
                    }
                }
                Some(WidgetKind::AlarmStopwatch) if !win.timer.is_stopwatch => {
                    let mut steps = (wheel_delta as f32 / 120.0).round() as i64;
                    if wheel_delta != 0 && steps == 0 {
                        steps = i64::from(wheel_delta.signum());
                    }
                    adjust_widget_timer_secs(&mut win.timer, steps * 60);
                    win.force_redraw = true;
                }
                _ => {}
            }
            break;
        }
    }

    pub fn handle_char(&mut self, ch: char, cfg: &mut MiniGlassConfig) {
        let Some((id, focus)) = self.focused_text_widget.clone() else {
            return;
        };
        match focus {
            TodoInputFocus::None => {}
            TodoInputFocus::NewTaskText => {
                if !ch.is_control() {
                    if let Some(win) = self.windows.get_mut(&id) {
                        if win.todo_draft_text.chars().count() < 120 {
                            win.todo_draft_text.push(ch);
                            win.force_redraw = true;
                        }
                    }
                }
            }
            TodoInputFocus::NewTaskDeadline => {
                if !ch.is_control() {
                    if let Some(win) = self.windows.get_mut(&id) {
                        if win.todo_custom_deadline_buf.chars().count() < 20 {
                            win.todo_custom_deadline_buf.push(ch);
                            let trimmed = win.todo_custom_deadline_buf.trim().to_string();
                            win.todo_draft_deadline = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed)
                            };
                            win.force_redraw = true;
                        }
                    }
                }
            }
            TodoInputFocus::EditTaskText(_) => {
                if !ch.is_control() {
                    if let Some(win) = self.windows.get_mut(&id) {
                        if win.todo_edit_text.chars().count() < 120 {
                            win.todo_edit_text.push(ch);
                            win.force_redraw = true;
                        }
                    }
                }
            }
            TodoInputFocus::EditTaskDeadline(_) => {
                if !ch.is_control() {
                    if let Some(win) = self.windows.get_mut(&id) {
                        if win.todo_edit_deadline_buf.chars().count() < 20 {
                            win.todo_edit_deadline_buf.push(ch);
                            let trimmed = win.todo_edit_deadline_buf.trim().to_string();
                            win.todo_edit_deadline = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed)
                            };
                            win.force_redraw = true;
                        }
                    }
                }
            }
            TodoInputFocus::QuickNote => {
                if (!ch.is_control() || ch == '\r' || ch == '\n')
                    && cfg.widgets.quick_note.chars().count() < MAX_QUICK_NOTE_CHARS
                {
                    if ch == '\r' {
                        cfg.widgets.quick_note.push('\n');
                    } else {
                        cfg.widgets.quick_note.push(ch);
                    }
                    self.config_dirty = true;
                }
            }
        }
    }

    pub fn handle_key(&mut self, vk: u16, cfg: &mut MiniGlassConfig) {
        let Some((id, focus)) = self.focused_text_widget.clone() else {
            return;
        };
        if vk == VK_ESCAPE.0 {
            if matches!(
                focus,
                TodoInputFocus::EditTaskText(_) | TodoInputFocus::EditTaskDeadline(_)
            ) {
                if let Some(win) = self.windows.get_mut(&id) {
                    win.todo_edit_text.clear();
                    win.todo_edit_deadline = None;
                    win.todo_edit_deadline_buf.clear();
                }
            }
            self.clear_text_focus(cfg);
            return;
        }
        match focus {
            TodoInputFocus::None => {}
            TodoInputFocus::NewTaskText => {
                if vk == VK_BACK.0 {
                    if let Some(win) = self.windows.get_mut(&id) {
                        win.todo_draft_text.pop();
                        win.force_redraw = true;
                    }
                } else if vk == VK_RETURN.0 {
                    self.commit_draft_todo(&id, cfg);
                } else if vk == VK_TAB.0 {
                    self.set_text_focus(&id, TodoInputFocus::NewTaskDeadline);
                }
            }
            TodoInputFocus::NewTaskDeadline => {
                if vk == VK_BACK.0 {
                    if let Some(win) = self.windows.get_mut(&id) {
                        win.todo_custom_deadline_buf.pop();
                        let trimmed = win.todo_custom_deadline_buf.trim().to_string();
                        win.todo_draft_deadline = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        };
                        win.force_redraw = true;
                    }
                } else if vk == VK_RETURN.0 {
                    if self.commit_draft_todo(&id, cfg) {
                        self.set_text_focus(&id, TodoInputFocus::NewTaskText);
                    }
                } else if vk == VK_TAB.0 {
                    self.set_text_focus(&id, TodoInputFocus::NewTaskText);
                }
            }
            TodoInputFocus::EditTaskText(idx) => {
                if vk == VK_BACK.0 {
                    if let Some(win) = self.windows.get_mut(&id) {
                        win.todo_edit_text.pop();
                        win.force_redraw = true;
                    }
                } else if vk == VK_RETURN.0 {
                    self.commit_edit_todo(&id, idx, cfg);
                } else if vk == VK_TAB.0 {
                    self.set_text_focus(&id, TodoInputFocus::EditTaskDeadline(idx));
                }
            }
            TodoInputFocus::EditTaskDeadline(idx) => {
                if vk == VK_BACK.0 {
                    if let Some(win) = self.windows.get_mut(&id) {
                        win.todo_edit_deadline_buf.pop();
                        let trimmed = win.todo_edit_deadline_buf.trim().to_string();
                        win.todo_edit_deadline = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        };
                        win.force_redraw = true;
                    }
                } else if vk == VK_RETURN.0 {
                    self.commit_edit_todo(&id, idx, cfg);
                } else if vk == VK_TAB.0 {
                    self.set_text_focus(&id, TodoInputFocus::EditTaskText(idx));
                }
            }
            TodoInputFocus::QuickNote => {
                if vk == VK_BACK.0 {
                    cfg.widgets.quick_note.pop();
                    self.config_dirty = true;
                }
            }
        }
    }

    pub fn handle_focus_lost(&mut self, hwnd_raw: isize, cfg: &MiniGlassConfig) {
        let Some(id) = self
            .windows
            .iter()
            .find(|(_, w)| w.surface.hwnd.0 as isize == hwnd_raw)
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        if self
            .focused_text_widget
            .as_ref()
            .is_some_and(|(fid, _)| fid == &id)
        {
            self.clear_text_focus(cfg);
        } else if !cfg.widgets.edit_mode {
            if let Some(win) = self.windows.get(&id) {
                win.surface.restore_no_activate();
                win.surface.set_topmost(false);
                win.surface.send_to_bottom();
            }
        }
    }

    pub fn handle_mouse_with_events(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
        cfg: &mut MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> Vec<WidgetEvent> {
        self.handle_mouse(hwnd_raw, msg, x_px, y_px, cfg, monitors);
        self.take_events()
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

        if msg == WM_RBUTTONUP {
            let Some(mon) = self.windows.get(&id).map(|w| w.monitor.clone()) else {
                return;
            };
            let Some(inst_snapshot) = cfg.widgets.instances.iter().find(|i| i.id == id).cloned()
            else {
                return;
            };
            let menu_theme = GlassMenuTheme {
                tokens: ThemeTokens::from_preset(inst_snapshot.theme_override.unwrap_or(cfg.theme)),
                accent: self.last_accent,
                opacity: cfg.glass.effective_popups(),
            };
            if let Some(choice) = show_widget_context_menu(
                &self.device,
                &menu_theme,
                &inst_snapshot,
                cfg.widgets.edit_mode,
                cfg.language,
            ) {
                match choice {
                    WidgetContextChoice::Configure => {
                        self.pending_events.push(WidgetEvent::ConfigureWidget {
                            widget_id: id,
                            kind: inst_snapshot.kind,
                        });
                    }
                    WidgetContextChoice::ToggleEditMode => {
                        cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                        self.config_dirty = true;
                        self.pending_events.push(WidgetEvent::ToggleEditMode {
                            enabled: cfg.widgets.edit_mode,
                        });
                    }
                    WidgetContextChoice::SetThemeOverride(theme) => {
                        if let Some(inst) = cfg.widgets.instances.iter_mut().find(|i| i.id == id) {
                            inst.theme_override = theme;
                            self.config_dirty = true;
                            self.pending_events.push(WidgetEvent::SetThemeOverride {
                                widget_id: id,
                                theme,
                            });
                        }
                    }
                    WidgetContextChoice::RemoveWidget => {
                        cfg.widgets.instances.retain(|i| i.id != id);
                        self.windows.remove(&id);
                        self.config_dirty = true;
                        self.pending_events
                            .push(WidgetEvent::RemoveWidget { widget_id: id });
                    }
                    WidgetContextChoice::AddWidget(kind) => {
                        let (w, h) = kind.default_size();
                        let (ox, oy) = centered_widget_origin_dip(
                            &mon,
                            w,
                            h,
                            cfg.widgets.instances.len(),
                        );
                        let new_id = next_unique_widget_id(&cfg.widgets.instances);
                        cfg.widgets.enabled = true;
                        cfg.widgets.instances.push(WidgetInstanceConfig {
                            id: new_id,
                            kind,
                            monitor_id: mon.id.clone(),
                            x: ox,
                            y: oy,
                            width: w,
                            height: h,
                            opacity: 1.0,
                            theme_override: None,
                            visible: true,
                        });
                        let _ = self.sync_widgets(cfg, monitors);
                        self.config_dirty = true;
                        self.pending_events.push(WidgetEvent::AddWidget {
                            kind,
                            monitor_id: mon.id,
                        });
                    }
                }
            }
            return;
        }

        let dip_x = x_px as f32 / scale.max(0.5);
        let dip_y = y_px as f32 / scale.max(0.5);
        if let Some(win) = self.windows.get_mut(&id) {
            win.cursor_local = Some([dip_x, dip_y]);
        }

        if msg == WM_LBUTTONDOWN {
            let mut action_hit = None;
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
                if let Some(WidgetHitAction::MediaSeek {
                    bar_x,
                    bar_w,
                    duration_sec,
                }) = action_hit
                {
                    let ratio = ((dip_x - bar_x) / bar_w.max(1.0)).clamp(0.0, 1.0);
                    let target = ratio as f64 * duration_sec;
                    win.seeking_media = Some((bar_x, bar_w, duration_sec));
                    win.seek_preview_sec = Some(target);
                    win.last_live_seek_sec = target;
                    unsafe {
                        SetCapture(win.surface.hwnd);
                    }
                    let _ = seek_media_position(target);
                    return;
                }
                if cfg.widgets.edit_mode {
                    let mut start_drag_or_resize = false;
                    if matches!(action_hit, Some(WidgetHitAction::ResizeCorner)) {
                        win.resizing = true;
                        start_drag_or_resize = true;
                    } else if action_hit.is_none() {
                        win.dragging = true;
                        start_drag_or_resize = true;
                    }
                    if start_drag_or_resize {
                        if win.dragging && self.cached_backdrops.is_empty() {
                            win.surface.begin_live_drag_backdrop(2);
                        }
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
            let keeps_text_focus = matches!(
                action_hit,
                Some(
                    WidgetHitAction::TodoFocusComposer
                        | WidgetHitAction::TodoSetDraftDeadline(_)
                        | WidgetHitAction::TodoFocusDraftDeadlineCustom
                        | WidgetHitAction::TodoStartEdit(_)
                        | WidgetHitAction::TodoFocusEditText(_)
                        | WidgetHitAction::TodoSetEditDeadline(_)
                        | WidgetHitAction::TodoFocusEditDeadlineCustom(_)
                        | WidgetHitAction::NoteFocus
                )
            );
            if !keeps_text_focus {
                self.clear_text_focus(cfg);
            }
            if let Some(act) = action_hit {
                self.apply_hit_action(&id, act, cfg);
            }
        } else if msg == WM_MOUSEMOVE {
            if let Some(win) = self.windows.get_mut(&id) {
                if let Some((bar_x, bar_w, duration_sec)) = win.seeking_media {
                    let ratio = ((dip_x - bar_x) / bar_w.max(1.0)).clamp(0.0, 1.0);
                    let target = ratio as f64 * duration_sec;
                    win.seek_preview_sec = Some(target);
                    if (target - win.last_live_seek_sec).abs() >= 0.4 {
                        win.last_live_seek_sec = target;
                        let _ = seek_media_position(target);
                    }
                    return;
                }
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
                        if let Some(bd) =
                            Self::backdrop_for_rect(&self.cached_backdrops, gx, gy, gw, gh)
                        {
                            win.surface.set_shared_backdrop(bd, gx, gy, gw, gh);
                        } else if win.dragging {
                            win.surface.update_live_drag_position(gx, gy);
                        }
                        self.config_dirty = true;
                    }
                }
            }
        } else if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
            if let Some(win) = self.windows.get_mut(&id) {
                if let Some((bar_x, bar_w, duration_sec)) = win.seeking_media.take() {
                    if msg == WM_LBUTTONUP {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let ratio = ((dip_x - bar_x) / bar_w.max(1.0)).clamp(0.0, 1.0);
                        let target = ratio as f64 * duration_sec;
                        let _ = seek_media_position(target);
                    }
                    win.seek_preview_sec = None;
                    return;
                }
            }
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
                        if let Some(target_mon) =
                            monitors.iter().find(|m| m.contains_point(center_gx, center_gy))
                        {
                            if target_mon.id != win.monitor.id {
                                let abs_x = win.monitor.x + (inst.x as f32 * scale).round() as i32;
                                let abs_y = win.monitor.y + (inst.y as f32 * scale).round() as i32;
                                inst.monitor_id = target_mon.id.clone();
                                inst.x = ((abs_x - target_mon.x) as f32 / target_mon.scale_factor)
                                    .round() as i32;
                                inst.y = ((abs_y - target_mon.y) as f32 / target_mon.scale_factor)
                                    .round() as i32;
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
                        let (sx, sy, sw, sh) = clamp_widget_dip(sx, sy, sw, sh, &win.monitor);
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
                        if let Some(bd) =
                            Self::backdrop_for_rect(&self.cached_backdrops, gx, gy, gw, gh)
                        {
                            win.surface.clear_live_drag_backdrop();
                            win.surface.set_shared_backdrop(bd, gx, gy, gw, gh);
                        } else {
                            win.surface.end_live_drag_backdrop(2);
                        }
                        self.config_dirty = true;
                    }
                }
                win.dragging = false;
                win.resizing = false;
                win.force_redraw = true;
                let has_focus = self
                    .focused_text_widget
                    .as_ref()
                    .is_some_and(|(fid, _)| fid == &id);
                if !cfg.widgets.edit_mode && !has_focus {
                    win.surface.set_topmost(false);
                    win.surface.send_to_bottom();
                }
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
            WidgetHitAction::TodoSelectTab(tab) => {
                if let Some(win) = self.windows.get_mut(widget_id) {
                    win.todo_tab = tab;
                    win.force_redraw = true;
                }
            }
            WidgetHitAction::TodoFocusComposer => {
                self.set_text_focus(widget_id, TodoInputFocus::NewTaskText);
            }
            WidgetHitAction::TodoAdd => {
                let committed = self.commit_draft_todo(widget_id, cfg);
                if !committed {
                    self.set_text_focus(widget_id, TodoInputFocus::NewTaskText);
                }
            }
            WidgetHitAction::TodoClearCompleted => {
                let before = cfg.widgets.todos.len();
                cfg.widgets.todos.retain(|t| !t.done);
                if cfg.widgets.todos.len() != before {
                    self.config_dirty = true;
                }
                if let Some(win) = self.windows.get_mut(widget_id) {
                    win.todo_edit_text.clear();
                    win.todo_edit_deadline = None;
                    win.todo_edit_deadline_buf.clear();
                    win.force_redraw = true;
                }
                self.clear_text_focus(cfg);
            }
            WidgetHitAction::TodoSetDraftDeadline(val) => {
                if let Some(win) = self.windows.get_mut(widget_id) {
                    win.todo_draft_deadline = val.clone();
                    win.todo_custom_deadline_buf = val.unwrap_or_default();
                    win.force_redraw = true;
                }
                self.set_text_focus(widget_id, TodoInputFocus::NewTaskText);
            }
            WidgetHitAction::TodoFocusDraftDeadlineCustom => {
                self.set_text_focus(widget_id, TodoInputFocus::NewTaskDeadline);
            }
            WidgetHitAction::TodoToggle(idx) => {
                if let Some(todo) = cfg.widgets.todos.get_mut(idx) {
                    todo.done = !todo.done;
                    self.config_dirty = true;
                }
            }
            WidgetHitAction::TodoDelete(idx) => {
                if idx < cfg.widgets.todos.len() {
                    cfg.widgets.todos.remove(idx);
                    self.config_dirty = true;
                }
                if matches!(
                    self.focused_for_widget(widget_id),
                    TodoInputFocus::EditTaskText(_) | TodoInputFocus::EditTaskDeadline(_)
                ) {
                    if let Some(win) = self.windows.get_mut(widget_id) {
                        win.todo_edit_text.clear();
                        win.todo_edit_deadline = None;
                        win.todo_edit_deadline_buf.clear();
                    }
                    self.clear_text_focus(cfg);
                }
            }
            WidgetHitAction::TodoStartEdit(idx) => {
                if let Some(todo) = cfg.widgets.todos.get(idx).cloned() {
                    if let Some(win) = self.windows.get_mut(widget_id) {
                        win.todo_edit_text = todo.text;
                        win.todo_edit_deadline = todo.deadline.clone();
                        win.todo_edit_deadline_buf = todo.deadline.unwrap_or_default();
                    }
                    self.set_text_focus(widget_id, TodoInputFocus::EditTaskText(idx));
                }
            }
            WidgetHitAction::TodoFocusEditText(idx) => {
                self.set_text_focus(widget_id, TodoInputFocus::EditTaskText(idx));
            }
            WidgetHitAction::TodoSetEditDeadline(val) => {
                let edit_idx = match self.focused_for_widget(widget_id) {
                    TodoInputFocus::EditTaskText(i) | TodoInputFocus::EditTaskDeadline(i) => Some(i),
                    _ => None,
                };
                if let Some(win) = self.windows.get_mut(widget_id) {
                    win.todo_edit_deadline = val.clone();
                    win.todo_edit_deadline_buf = val.unwrap_or_default();
                    win.force_redraw = true;
                }
                if let Some(idx) = edit_idx {
                    self.set_text_focus(widget_id, TodoInputFocus::EditTaskText(idx));
                }
            }
            WidgetHitAction::TodoFocusEditDeadlineCustom(idx) => {
                self.set_text_focus(widget_id, TodoInputFocus::EditTaskDeadline(idx));
            }
            WidgetHitAction::TodoCommitEdit(idx) => {
                self.commit_edit_todo(widget_id, idx, cfg);
            }
            WidgetHitAction::TodoCancelEdit => {
                if let Some(win) = self.windows.get_mut(widget_id) {
                    win.todo_edit_text.clear();
                    win.todo_edit_deadline = None;
                    win.todo_edit_deadline_buf.clear();
                    win.force_redraw = true;
                }
                self.clear_text_focus(cfg);
            }
            WidgetHitAction::NoteFocus => {
                self.set_text_focus(widget_id, TodoInputFocus::QuickNote);
            }
            WidgetHitAction::NoteClear => {
                if !cfg.widgets.quick_note.is_empty() {
                    cfg.widgets.quick_note.clear();
                    self.config_dirty = true;
                }
            }
            WidgetHitAction::CalcButton(lbl) => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.calc.press(&lbl);
                }
            }
            WidgetHitAction::TimerStartPause => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    if !w.timer.is_stopwatch && w.timer.remaining_secs <= 0.0 {
                        w.timer.remaining_secs = w.timer.total_secs.max(60.0);
                        if w.timer.total_secs <= 0.0 {
                            w.timer.total_secs = 60.0;
                        }
                    }
                    w.timer.running = !w.timer.running;
                }
            }
            WidgetHitAction::TimerReset => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.timer.running = false;
                    w.timer.elapsed_secs = 0.0;
                    w.timer.remaining_secs = w.timer.total_secs;
                }
            }
            WidgetHitAction::TimerPreset(mins) => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    w.timer.running = true;
                    w.timer.is_stopwatch = mins == 0;
                    w.timer.elapsed_secs = 0.0;
                    if mins > 0 {
                        let secs = (mins * 60) as f32;
                        w.timer.total_secs = secs;
                        w.timer.remaining_secs = secs;
                    }
                }
            }
            WidgetHitAction::TimerAdjustSecs(delta) => {
                if let Some(w) = self.windows.get_mut(widget_id) {
                    if !w.timer.is_stopwatch {
                        adjust_widget_timer_secs(&mut w.timer, delta);
                    }
                }
            }
            WidgetHitAction::BatteryRefresh => {
                self.pending_events.push(WidgetEvent::RefreshBattery);
            }
            WidgetHitAction::CloseWidget => {
                cfg.widgets.instances.retain(|i| i.id != widget_id);
                self.windows.remove(widget_id);
                self.config_dirty = true;
            }
            WidgetHitAction::ResizeCorner | WidgetHitAction::MediaSeek { .. } => {}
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
        battery: &BatterySnapshot,
        dt: f32,
        time_sec: f32,
    ) -> Result<bool> {
        if !cfg.widgets.enabled {
            return Ok(false);
        }

        self.last_accent = accent;
        let mut any_animating = false;
        let edit_mode = cfg.widgets.edit_mode;
        let edit_changed = edit_mode != self.last_edit_mode;
        self.last_edit_mode = edit_mode;

        for inst in &cfg.widgets.instances {
            if !inst.visible {
                continue;
            }
            let todo_focus = self.focused_for_widget(&inst.id);
            let Some(win) = self.windows.get_mut(&inst.id) else {
                continue;
            };

            if edit_changed {
                win.force_redraw = true;
                if edit_mode {
                    win.surface.set_topmost(true);
                } else {
                    win.surface.set_topmost(false);
                    win.surface.send_to_bottom();
                }
            }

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

            let mut tokens = inst
                .theme_override
                .map(ThemeTokens::from_preset)
                .unwrap_or_else(|| global_tokens.clone());

            let focus_mul = focus_opacity_multiplier(inst.kind, self.focus_dimming);
            let content_alpha_mul = if focus_mul < 0.99 {
                0.45 + 0.55 * focus_mul
            } else {
                1.0
            };
            tokens.text_primary[3] *= content_alpha_mul;
            tokens.text_secondary[3] *= content_alpha_mul;
            let widget_accent = [
                accent[0],
                accent[1],
                accent[2],
                accent[3] * content_alpha_mul,
            ];
            let effective_spectrum = if cfg.enable_audio_visualizer {
                self.audio_spectrum
            } else {
                [0.0; 16]
            };

            let sw = win.surface.width as f32;
            let sh = win.surface.height as f32;
            let widget_opacity =
                (cfg.glass.effective_widgets() * inst.opacity.clamp(0.0, 1.0) * focus_mul)
                    .clamp(0.0, 1.0);
            let glass = make_widget_glass_uniform(
                &tokens,
                widget_accent,
                widget_opacity,
                sw,
                sh,
                win.monitor.scale_factor,
                time_sec,
                edit_mode,
            );

            // Decode SMTC album art if changed
            if inst.kind == WidgetKind::MediaPlayer {
                let sig = compute_artwork_sig(
                    &media.title,
                    &media.artist,
                    media.thumbnail_bytes.as_deref(),
                );
                if sig != win.last_album_sig {
                    win.last_album_sig = sig;
                    win.album_art_bmp = media.thumbnail_bytes.as_ref().and_then(|bytes| {
                        let img = decode_bounded_thumbnail(bytes)?;
                        let (aw, ah) = img.dimensions();
                        create_bitmap_from_rgba(&win.surface.d2d_ctx, aw, ah, img.as_raw())
                    });
                }
            }

            let todos = &cfg.widgets.todos;
            let note = &cfg.widgets.quick_note;
            let calc = &win.calc;
            let timer = &win.timer;
            let album_bmp = win.album_art_bmp.as_ref();
            let seek_preview = win.seek_preview_sec;
            let cursor_local = win.cursor_local;
            let hovered_hit_idx = cursor_local.and_then(|[cx, cy]| {
                win.hits.iter().rposition(|h| {
                    cx >= h.rect[0]
                        && cx <= h.rect[0] + h.rect[2]
                        && cy >= h.rect[1]
                        && cy <= h.rect[1] + h.rect[3]
                })
            });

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
                win.monitor.scale_factor.to_bits().hash(&mut h);
                win.backdrop_version.hash(&mut h);
                edit_mode.hash(&mut h);
                focus_mul.to_bits().hash(&mut h);
                std::mem::discriminant(&inst.kind).hash(&mut h);
                match inst.kind {
                    WidgetKind::MediaPlayer => {
                        media.active.hash(&mut h);
                        media.is_playing.hash(&mut h);
                        win.last_album_sig.hash(&mut h);
                        seek_preview.map(|s| (s * 10.0).round() as i64).hash(&mut h);
                        if media.active {
                            let pos_q = if media.is_playing {
                                media.live_position_sec().floor() as i64
                            } else {
                                media.position_sec.floor() as i64
                            };
                            pos_q.hash(&mut h);
                            (media.duration_sec.round() as i64).hash(&mut h);
                        }
                        let spectrum_active = media.active
                            && media.is_playing
                            && effective_spectrum.iter().any(|&v| v > 0.01);
                        spectrum_active.hash(&mut h);
                        if spectrum_active {
                            for b in effective_spectrum {
                                ((b * 48.0).round() as u8).hash(&mut h);
                            }
                        }
                    }
                    WidgetKind::ClockCalendar => {
                        let st =
                            unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                        st.wYear.hash(&mut h);
                        st.wMonth.hash(&mut h);
                        st.wDay.hash(&mut h);
                        st.wHour.hash(&mut h);
                        st.wMinute.hash(&mut h);
                    }
                    WidgetKind::TodoNotes => {
                        note.hash(&mut h);
                        win.todo_tab.hash(&mut h);
                        todo_focus.hash(&mut h);
                        win.todo_draft_text.hash(&mut h);
                        win.todo_draft_deadline.hash(&mut h);
                        win.todo_custom_deadline_buf.hash(&mut h);
                        win.todo_edit_text.hash(&mut h);
                        win.todo_edit_deadline.hash(&mut h);
                        win.todo_edit_deadline_buf.hash(&mut h);
                        (win.todo_scroll_y.round() as i32).hash(&mut h);
                        hovered_hit_idx.hash(&mut h);
                        let st =
                            unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                        st.wYear.hash(&mut h);
                        st.wMonth.hash(&mut h);
                        st.wDay.hash(&mut h);
                        todos.len().hash(&mut h);
                        for t in todos {
                            t.id.hash(&mut h);
                            t.text.hash(&mut h);
                            t.done.hash(&mut h);
                            t.deadline.hash(&mut h);
                        }
                    }
                    WidgetKind::Calculator => {
                        calc.display.hash(&mut h);
                        calc.acc.map(|v| v.to_bits()).hash(&mut h);
                        calc.pending_op.hash(&mut h);
                        calc.clear_next.hash(&mut h);
                    }
                    WidgetKind::AlarmStopwatch => {
                        timer.running.hash(&mut h);
                        timer.is_stopwatch.hash(&mut h);
                        (timer.total_secs.round() as u64).hash(&mut h);
                        let disp_secs = if timer.is_stopwatch {
                            timer.elapsed_secs as u64
                        } else {
                            timer.remaining_secs.ceil() as u64
                        };
                        disp_secs.hash(&mut h);
                    }
                    WidgetKind::SystemMonitor => {
                        (hw.cpu_percent.round() as i32).hash(&mut h);
                        (hw.ram_percent.round() as i32).hash(&mut h);
                        (hw.disk_percent.round() as i32).hash(&mut h);
                        ((hw.net_kb_per_sec / 10.0).round() as i64).hash(&mut h);
                        hw.gpu_percent.map(|g| g.round() as i32).hash(&mut h);
                        hw.gpu_temp_c.hash(&mut h);
                        hw.disks.len().hash(&mut h);
                    }
                    WidgetKind::Battery => {
                        battery.revision.hash(&mut h);
                        cfg.battery.enabled.hash(&mut h);
                        cfg.battery.low_battery_threshold.hash(&mut h);
                        cfg.battery.critical_battery_threshold.hash(&mut h);
                        let visible = cfg.battery.visible_sorted_devices(&battery.devices);
                        visible.len().hash(&mut h);
                        for d in &visible {
                            d.id.hash(&mut h);
                            d.name.hash(&mut h);
                            d.percentage.hash(&mut h);
                            d.is_charging.hash(&mut h);
                            d.is_asleep.hash(&mut h);
                            d.estimated_minutes_left.hash(&mut h);
                            let (_, crit_th) = cfg.battery.get_device_thresholds(&d.id);
                            if cfg.battery.enabled && !d.is_charging && d.percentage <= crit_th {
                                any_animating = true;
                                ((time_sec * 12.0).round() as i32).hash(&mut h);
                            }
                        }
                    }
                }
                h.finish()
            };

            if !win.force_redraw
                && !win.dragging
                && !win.resizing
                && win.seeking_media.is_none()
                && render_hash == win.last_render_hash
            {
                continue;
            }

            let dwrite = win.surface.device.dwrite_factory.clone();
            let d2d_factory = win.surface.device.d2d_factory.clone();
            let hits = &mut win.hits;
            hits.clear();
            let todo_tab = win.todo_tab;
            let todo_draft_text = win.todo_draft_text.clone();
            let todo_draft_deadline = win.todo_draft_deadline.clone();
            let todo_custom_deadline_buf = win.todo_custom_deadline_buf.clone();
            let todo_edit_text = win.todo_edit_text.clone();
            let todo_edit_deadline = win.todo_edit_deadline.clone();
            let todo_edit_deadline_buf = win.todo_edit_deadline_buf.clone();
            let mut todo_scroll_y = win.todo_scroll_y;
            let mut todo_max_scroll_y = win.todo_max_scroll_y;

            let outcome = win.surface.render_frame_deferred_commit(&[glass], |ctx, dip_w, dip_h| {
                let todo_ui = TodoRenderState {
                    tab: todo_tab,
                    focus: todo_focus,
                    draft_text: &todo_draft_text,
                    draft_deadline: todo_draft_deadline.as_deref(),
                    custom_deadline_buf: &todo_custom_deadline_buf,
                    edit_text: &todo_edit_text,
                    edit_deadline: todo_edit_deadline.as_deref(),
                    edit_deadline_buf: &todo_edit_deadline_buf,
                    scroll_y: &mut todo_scroll_y,
                    max_scroll_y: &mut todo_max_scroll_y,
                    cursor: cursor_local,
                };
                draw_widget_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    inst.kind,
                    cfg,
                    &tokens,
                    widget_accent,
                    hw,
                    media,
                    &effective_spectrum,
                    battery,
                    time_sec,
                    seek_preview,
                    todos,
                    note,
                    todo_ui,
                    calc,
                    timer,
                    album_bmp,
                    edit_mode,
                    hits,
                );
            })?;
            if outcome == miniglass_render::RenderOutcome::DeviceLost {
                break;
            }
            win.todo_scroll_y = todo_scroll_y;
            win.todo_max_scroll_y = todo_max_scroll_y;
            win.last_render_hash = render_hash;
            win.force_redraw = false;
        }

        Ok(any_animating)
    }
}

pub fn next_unique_widget_id(instances: &[miniglass_core::WidgetInstanceConfig]) -> String {
    let mut n = 1usize;
    loop {
        let candidate = format!("w-{n}");
        if !instances.iter().any(|i| i.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub fn centered_widget_origin_dip(
    mon: &MonitorInfo,
    w: i32,
    h: i32,
    cascade_index: usize,
) -> (i32, i32) {
    let scale = mon.scale_factor.max(0.5);
    let work_x_dip = ((mon.work_x - mon.x) as f32 / scale).round() as i32;
    let work_y_dip = ((mon.work_y - mon.y) as f32 / scale).round() as i32;
    let work_w_dip = (mon.work_width as f32 / scale).round() as i32;
    let work_h_dip = (mon.work_height as f32 / scale).round() as i32;
    let cascade = ((cascade_index % 4) as i32 - 1) * 24;
    let raw_x = work_x_dip + ((work_w_dip - w) / 2) + cascade;
    let raw_y = work_y_dip + ((work_h_dip - h) / 2) + cascade;
    let (cx, cy, _, _) = clamp_widget_dip(raw_x, raw_y, w, h, mon);
    (cx, cy)
}

pub fn clamp_widget_dip(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    mon: &MonitorInfo,
) -> (i32, i32, i32, i32) {
    let scale = mon.scale_factor.max(0.5);
    let min_x = ((mon.work_x - mon.x) as f32 / scale).round() as i32 + 12;
    let min_y = ((mon.work_y - mon.y) as f32 / scale).round() as i32 + 12;
    let work_w_dip = (mon.work_width as f32 / scale).round() as i32;
    let work_h_dip = (mon.work_height as f32 / scale).round() as i32;
    let max_w = (work_w_dip - 24).max(180);
    let max_h = (work_h_dip - 24).max(120);
    let cw = w.clamp(180, max_w);
    let ch = h.clamp(120, max_h);
    let max_x = (min_x + work_w_dip - 24 - cw).max(min_x);
    let max_y = (min_y + work_h_dip - 24 - ch).max(min_y);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y), cw, ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        add_days_ymd, classify_deadline, days_in_month, format_mm_ss, DeadlineUrgency,
    };
    use miniglass_core::ThemeId;

    #[test]
    fn clamp_widget_keeps_widgets_inside_monitor_work_area() {
        let mon = MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            work_x: 0,
            work_y: 0,
            work_width: 2560,
            work_height: 1368, // Dock reserved bottom
            dpi_x: 120,
            dpi_y: 120,
            scale_factor: 1.25,
            refresh_hz: 180,
            is_portrait: false,
            hmonitor_raw: 0,
        };
        let (x, y, w, h) = clamp_widget_dip(-200, 5000, 300, 300, &mon);
        assert!(x >= 12);
        assert!(y + h <= (1368.0f32 / 1.25).round() as i32 - 12);
        assert_eq!((w, h), (300, 300));
    }

    #[test]
    fn unique_widget_id_skips_existing_after_deletion() {
        let list = vec![
            miniglass_core::WidgetInstanceConfig {
                id: "w-1".into(),
                ..Default::default()
            },
            miniglass_core::WidgetInstanceConfig {
                id: "w-3".into(),
                ..Default::default()
            },
        ];
        assert_eq!(next_unique_widget_id(&list), "w-2");
    }

    #[test]
    fn media_timestamp_and_calc_state_behave_cleanly() {
        assert_eq!(format_mm_ss(68.0), "1:08");
        assert_eq!(format_mm_ss(162.0), "2:42");
        assert_eq!(format_mm_ss(-5.0), "0:00");

        let mut calc = CalcState::default();
        calc.press("9");
        calc.press("÷");
        calc.press("2");
        calc.press("=");
        assert_eq!(calc.display, "4.5");
        calc.press("C");
        assert_eq!(calc.display, "0");

        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2025, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn widget_events_drain_cleanly() {
        let dev = RenderDevice::new().expect("render device");
        let mut ctrl = WidgetsController::new(dev);
        ctrl.pending_events
            .push(WidgetEvent::ToggleEditMode { enabled: true });
        ctrl.pending_events.push(WidgetEvent::SetThemeOverride {
            widget_id: "w-clock".into(),
            theme: Some(ThemeId::OledPure),
        });
        let drained = ctrl.take_events();
        assert_eq!(drained.len(), 2);
        assert!(ctrl.take_events().is_empty());
    }

    #[test]
    fn todo_deadline_helpers_classify_dates_and_custom_text() {
        use miniglass_core::i18n::Language;

        let today = (2026, 12, 8);
        assert_eq!(add_days_ymd(2026, 12, 30, 3), (2027, 1, 2));
        assert_eq!(add_days_ymd(2024, 2, 28, 1), (2024, 2, 29));
        assert_eq!(
            classify_deadline("2026-12-06", today, Language::En),
            ("Overdue · Dec 6".into(), DeadlineUrgency::Overdue)
        );
        assert_eq!(
            classify_deadline("2026-12-07", today, Language::En),
            ("Yesterday".into(), DeadlineUrgency::Overdue)
        );
        assert_eq!(
            classify_deadline("2026-12-08 18:00", today, Language::En),
            ("Today 18:00".into(), DeadlineUrgency::Today)
        );
        assert_eq!(
            classify_deadline("2026-12-09", today, Language::En),
            ("Tomorrow".into(), DeadlineUrgency::Soon)
        );
        assert_eq!(
            classify_deadline("2026-12-14", today, Language::En),
            ("Dec 14".into(), DeadlineUrgency::Normal)
        );
        assert_eq!(
            classify_deadline("Fri 17:00", today, Language::En),
            ("Fri 17:00".into(), DeadlineUrgency::Normal)
        );
        assert_eq!(
            classify_deadline("2027-01-14", today, Language::Es),
            (
                format!("{} 14", miniglass_core::i18n::month_short_name(Language::Es, 1)),
                DeadlineUrgency::Normal
            )
        );
        assert_eq!(
            classify_deadline("2026-12-14", today, Language::Ja),
            (
                format!("{} 14", miniglass_core::i18n::month_short_name(Language::Ja, 12)),
                DeadlineUrgency::Normal
            )
        );

        let items = vec![
            miniglass_core::config::TodoItem {
                id: "t-1".into(),
                text: "First".into(),
                done: false,
                deadline: None,
            },
            miniglass_core::config::TodoItem {
                id: "t-4".into(),
                text: "Fourth".into(),
                done: true,
                deadline: Some("2026-12-09".into()),
            },
        ];
        assert_eq!(next_todo_id(&items), "t-5");
    }

    #[test]
    fn audio_spectrum_sanitizes_and_focus_dimming_targets_secondary_widgets() {
        let dev = RenderDevice::new().expect("render device");
        let mut ctrl = WidgetsController::new(dev);

        let mut bands = [0.0f32; 16];
        bands[0] = -0.5;
        bands[1] = 0.65;
        bands[2] = 1.8;
        bands[3] = f32::NAN;
        ctrl.set_audio_spectrum(&bands);
        assert_eq!(ctrl.audio_spectrum()[0], 0.0);
        assert!((ctrl.audio_spectrum()[1] - 0.65).abs() < 1e-5);
        assert_eq!(ctrl.audio_spectrum()[2], 1.0);
        assert_eq!(ctrl.audio_spectrum()[3], 0.0);

        assert!(!ctrl.focus_dimming());
        assert_eq!(focus_opacity_multiplier(WidgetKind::MediaPlayer, false), 1.0);
        ctrl.set_focus_dimming(true);
        assert!(ctrl.focus_dimming());
        assert_eq!(focus_opacity_multiplier(WidgetKind::ClockCalendar, true), 1.0);
        assert_eq!(focus_opacity_multiplier(WidgetKind::AlarmStopwatch, true), 1.0);
        assert!(focus_opacity_multiplier(WidgetKind::MediaPlayer, true) < 0.6);
        assert!(focus_opacity_multiplier(WidgetKind::SystemMonitor, true) < 0.6);
        assert!(focus_opacity_multiplier(WidgetKind::TodoNotes, true) < 0.6);
    }

    #[test]
    fn parse_iso_ymd_and_classify_deadline_handle_non_ascii_utf8() {
        use crate::state::parse_iso_ymd;
        use miniglass_core::i18n::Language;

        let today = (2026, 12, 8);
        for input in [
            "mañana por la tarde",
            "日本語の期限です",
            "🔥🔥🔥🔥🔥",
        ] {
            assert_eq!(parse_iso_ymd(input), None, "input={input}");
            let (label, urgency) = classify_deadline(input, today, Language::En);
            assert_eq!(label, input);
            assert_eq!(urgency, DeadlineUrgency::Normal);
        }
    }

    #[test]
    fn artwork_sig_distinguishes_same_length_thumbnails() {
        let a = compute_artwork_sig("Track", "Artist", Some(b"1234"));
        let b = compute_artwork_sig("Track", "Artist", Some(b"5678"));
        assert_ne!(a, b);
    }
}
