pub mod context_menu;
pub mod snap;

use anyhow::Result;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use windows::core::w;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BRUSH_PROPERTIES,
    D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_BACK, VK_ESCAPE, VK_RETURN, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONUP,
};

use miniglass_core::{
    format_estimated_time, seek_media_position, send_media_action, BatterySnapshot,
    HardwareSnapshot, MediaAction, MediaSnapshot, MiniGlassConfig, MonitorInfo, ThemeId,
    ThemeTokens, WidgetInstanceConfig, WidgetKind,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, battery_status_color, create_bitmap_from_rgba, d2d_color,
    draw_battery_meter, draw_battery_sparkline, draw_charging_bolt_icon, draw_checkbox_icon,
    draw_close_icon, draw_glass_pill, draw_hairline_h, draw_media_glyph, draw_music_icon,
    draw_peripheral_icon, draw_text, draw_text_centered, hairline_color, surface_fill,
    CompositionSurface, GlassMenuTheme, GlassUniforms, MediaGlyph, RenderDevice, SharedBackdrop,
    UiTokens, WindowPlacement,
};

use crate::context_menu::{show_widget_context_menu, WidgetContextChoice};
use crate::snap::snap_rect;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WidgetEvent {
    ConfigureWidget {
        widget_id: String,
        kind: WidgetKind,
    },
    ToggleEditMode {
        enabled: bool,
    },
    SetThemeOverride {
        widget_id: String,
        theme: Option<ThemeId>,
    },
    RemoveWidget {
        widget_id: String,
    },
    AddWidget {
        kind: WidgetKind,
        monitor_id: String,
    },
    RefreshBattery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TodoTab {
    Tasks,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum TodoInputFocus {
    None,
    NewTaskText,
    NewTaskDeadline,
    EditTaskText(usize),
    EditTaskDeadline(usize),
    QuickNote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeadlineUrgency {
    Overdue,
    Today,
    Soon,
    Normal,
}

#[derive(Debug, Clone)]
enum WidgetHitAction {
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    MediaSeek {
        bar_x: f32,
        bar_w: f32,
        duration_sec: f64,
    },
    TodoSelectTab(TodoTab),
    TodoFocusComposer,
    TodoAdd,
    TodoClearCompleted,
    TodoSetDraftDeadline(Option<String>),
    TodoFocusDraftDeadlineCustom,
    TodoToggle(usize),
    TodoDelete(usize),
    TodoStartEdit(usize),
    TodoFocusEditText(usize),
    TodoSetEditDeadline(Option<String>),
    TodoFocusEditDeadlineCustom(usize),
    TodoCommitEdit(usize),
    TodoCancelEdit,
    NoteFocus,
    NoteClear,
    CalcButton(String),
    TimerStartPause,
    TimerReset,
    TimerPreset(u64),
    TimerAdjustSecs(i64),
    BatteryRefresh,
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
    total_secs: f32,
    remaining_secs: f32,
    running: bool,
    is_stopwatch: bool,
    elapsed_secs: f32,
}

impl Default for TimerState {
    fn default() -> Self {
        Self {
            total_secs: 25.0 * 60.0,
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
    pending_events: Vec<WidgetEvent>,
    cached_backdrops: Vec<(MonitorInfo, SharedBackdrop)>,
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
            pending_events: Vec::new(),
            cached_backdrops: Vec::new(),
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
                    if existing.surface.set_bounds(gx, gy, gw, gh, mon.scale_factor).is_ok() {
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
                if !ch.is_control() || ch == '\r' || ch == '\n' {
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

            let tokens = inst
                .theme_override
                .map(ThemeTokens::from_preset)
                .unwrap_or_else(|| global_tokens.clone());

            let sw = win.surface.width as f32;
            let sh = win.surface.height as f32;
            let widget_opacity =
                (cfg.glass.effective_widgets() * inst.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let glass = make_widget_glass_uniform(
                &tokens,
                accent,
                widget_opacity,
                sw,
                sh,
                win.monitor.scale_factor,
                time_sec,
                edit_mode,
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
                    }
                    WidgetKind::ClockCalendar => {
                        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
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
                        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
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

            win.surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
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
                    accent,
                    hw,
                    media,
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

#[allow(clippy::too_many_arguments)]
fn make_widget_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    opacity: f32,
    sw: f32,
    sh: f32,
    scale_factor: f32,
    time_sec: f32,
    edit_mode: bool,
) -> GlassUniforms {
    let pad = UiTokens::SHADOW_PAD * scale_factor;
    let mut uni = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
        (tokens.corner_radius * scale_factor).min((sw - pad * 2.0).min(sh - pad * 2.0) * 0.45),
        time_sec,
        if edit_mode { 0.35 } else { 0.0 },
        [sw * 0.5, sh * 0.5],
    );
    apply_surface_opacity(&mut uni, tokens, opacity);
    uni
}

struct TodoRenderState<'a> {
    tab: TodoTab,
    focus: TodoInputFocus,
    draft_text: &'a str,
    draft_deadline: Option<&'a str>,
    custom_deadline_buf: &'a str,
    edit_text: &'a str,
    edit_deadline: Option<&'a str>,
    edit_deadline_buf: &'a str,
    scroll_y: &'a mut f32,
    max_scroll_y: &'a mut f32,
    cursor: Option<[f32; 2]>,
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    kind: WidgetKind,
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    battery: &BatterySnapshot,
    time_sec: f32,
    seek_preview_sec: Option<f64>,
    todos: &[miniglass_core::config::TodoItem],
    note: &str,
    todo_ui: TodoRenderState<'_>,
    calc: &CalcState,
    timer: &TimerState,
    album_bmp: Option<&ID2D1Bitmap1>,
    edit_mode: bool,
    hits: &mut Vec<WidgetHit>,
) {
    let pad = UiTokens::SHADOW_PAD;
    let inset = 15.0;
    let inner = [
        pad + inset,
        pad + inset,
        (dip_w - (pad + inset) * 2.0).max(80.0),
        (dip_h - (pad + inset) * 2.0).max(60.0),
    ];

    match kind {
        WidgetKind::MediaPlayer => {
            draw_media_player_widget(
                ctx,
                dwrite,
                d2d_factory,
                inner,
                tokens,
                accent,
                media,
                seek_preview_sec,
                album_bmp,
                hits,
            );
        }
        WidgetKind::ClockCalendar => {
            draw_clock_calendar_widget(ctx, dwrite, inner, tokens, accent);
        }
        WidgetKind::TodoNotes => {
            draw_todo_notes_widget(
                ctx,
                dwrite,
                d2d_factory,
                inner,
                tokens,
                accent,
                todos,
                note,
                todo_ui,
                hits,
            );
        }
        WidgetKind::Calculator => {
            draw_calculator_widget(ctx, dwrite, inner, tokens, accent, calc, hits);
        }
        WidgetKind::AlarmStopwatch => {
            draw_timer_stopwatch_widget(ctx, dwrite, inner, tokens, accent, timer, edit_mode, hits);
        }
        WidgetKind::SystemMonitor => {
            draw_system_monitor_widget(ctx, dwrite, inner, tokens, accent, hw);
        }
        WidgetKind::Battery => {
            draw_battery_widget(
                ctx,
                dwrite,
                d2d_factory,
                inner,
                cfg,
                tokens,
                accent,
                battery,
                time_sec,
                hits,
            );
        }
    }

    if edit_mode {
        draw_edit_chrome(ctx, d2d_factory, dip_w, dip_h, pad, tokens, accent, hits);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_media_player_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    media: &MediaSnapshot,
    seek_preview_sec: Option<f64>,
    album_bmp: Option<&ID2D1Bitmap1>,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let soft_fill = surface_fill(tokens, 0.08);
    let is_tall = ih >= 164.0 && iw <= ih * 1.45;
    let display_pos_sec = seek_preview_sec
        .unwrap_or_else(|| media.live_position_sec())
        .max(0.0);
    let progress = if media.duration_sec > 0.5 {
        (display_pos_sec / media.duration_sec).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let can_seek = media.active && media.duration_sec > 0.5;

    let title = if media.active && !media.title.is_empty() {
        media.title.as_str()
    } else {
        "Nothing Playing"
    };
    let artist = if media.active && !media.artist.is_empty() {
        media.artist.as_str()
    } else {
        "Play audio to control"
    };

    if is_tall {
        let art_sz = (iw * 0.56).min(ih - 118.0).clamp(72.0, 140.0);
        let art_r = [ix + (iw - art_sz) * 0.5, iy, art_sz, art_sz];
        draw_album_artwork(ctx, d2d_factory, art_r, 18.0, tokens, accent, album_bmp, media.is_playing);

        let info_y = art_r[1] + art_sz + 12.0;
        draw_text_centered(ctx, dwrite, title, [ix, info_y, iw, 20.0], 15.0, 600, text_pri);
        draw_text_centered(ctx, dwrite, artist, [ix, info_y + 20.0, iw, 16.0], 11.5, 400, text_sec);

        let bar_y = info_y + 44.0;
        draw_glowing_progress_bar(ctx, [ix, bar_y, iw, 4.0], progress, soft_fill, accent, can_seek);
        if can_seek {
            hits.push(WidgetHit {
                rect: [ix, bar_y - 7.0, iw, 18.0],
                action: WidgetHitAction::MediaSeek {
                    bar_x: ix,
                    bar_w: iw,
                    duration_sec: media.duration_sec,
                },
            });
        }
        draw_media_timestamps(ctx, dwrite, [ix, bar_y + 7.0, iw, 14.0], media, display_pos_sec, text_sec);

        let ctrl_y = bar_y + 24.0;
        draw_media_transport(
            ctx,
            d2d_factory,
            ix + iw * 0.5,
            ctrl_y,
            44.0,
            tokens,
            accent,
            media.active,
            media.is_playing,
            hits,
        );
        return;
    }

    let art_sz = (ih + 2.0).clamp(72.0, 100.0);
    let art_y = iy + (ih - art_sz) * 0.5;
    let art_r = [ix, art_y, art_sz, art_sz];
    draw_album_artwork(ctx, d2d_factory, art_r, 16.0, tokens, accent, album_bmp, media.is_playing);

    let tx = ix + art_sz + 16.0;
    let tw = (ix + iw - tx).max(80.0);

    let eq_w = if media.active && media.is_playing { 20.0 } else { 0.0 };
    draw_text(ctx, dwrite, title, [tx, art_y + 1.0, (tw - eq_w).max(40.0), 21.0], 15.0, 600, text_pri, false, false);
    if media.active && media.is_playing {
        draw_equalizer_bars(ctx, [tx + tw - 14.0, art_y + 5.0, 14.0, 12.0], accent);
    }
    draw_text(ctx, dwrite, artist, [tx, art_y + 22.0, tw, 17.0], 12.0, 400, text_sec, false, false);

    let bar_y = art_y + 42.5;
    draw_glowing_progress_bar(ctx, [tx, bar_y, tw, 4.0], progress, soft_fill, accent, can_seek);
    if can_seek {
        hits.push(WidgetHit {
            rect: [tx, bar_y - 7.0, tw, 18.0],
            action: WidgetHitAction::MediaSeek {
                bar_x: tx,
                bar_w: tw,
                duration_sec: media.duration_sec,
            },
        });
    }
    draw_media_timestamps(ctx, dwrite, [tx, bar_y + 6.0, tw, 13.0], media, display_pos_sec, text_sec);

    let ctrl_cy = art_y + art_sz - 13.0;
    let span = (tw * 0.30).clamp(36.0, 48.0);
    draw_media_transport(
        ctx,
        d2d_factory,
        tx + tw * 0.5,
        ctrl_cy,
        span,
        tokens,
        accent,
        media.active,
        media.is_playing,
        hits,
    );
}

fn draw_media_timestamps(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    rect: [f32; 4],
    media: &MediaSnapshot,
    display_pos_sec: f64,
    color: [f32; 4],
) {
    let (pos_s, dur_s) = if media.active && media.duration_sec > 0.5 {
        (format_mm_ss(display_pos_sec), format_mm_ss(media.duration_sec))
    } else {
        ("--:--".to_string(), "--:--".to_string())
    };
    let muted = [color[0], color[1], color[2], color[3] * 0.85];
    draw_text(ctx, dwrite, &pos_s, [rect[0], rect[1], rect[2] * 0.5, rect[3]], 9.5, 500, muted, false, false);
    draw_text(
        ctx,
        dwrite,
        &dur_s,
        [rect[0] + rect[2] * 0.5, rect[1], rect[2] * 0.5, rect[3]],
        9.5,
        500,
        muted,
        true,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_media_transport(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    span: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    media_active: bool,
    is_playing: bool,
    hits: &mut Vec<WidgetHit>,
) {
    let play_w = 40.0;
    let play_h = 28.0;
    let side_sz = 30.0;
    let prev_r = [cx - span - side_sz * 0.5, cy - side_sz * 0.5, side_sz, side_sz];
    let play_r = [cx - play_w * 0.5, cy - play_h * 0.5, play_w, play_h];
    let next_r = [cx + span - side_sz * 0.5, cy - side_sz * 0.5, side_sz, side_sz];

    let (play_fill, play_border, play_icon_col) = if !media_active {
        (
            surface_fill(tokens, 0.11),
            hairline_color(tokens, 0.16),
            tokens.text_primary,
        )
    } else if is_playing {
        (
            [accent[0], accent[1], accent[2], if tokens.dark { 0.28 } else { 0.84 }],
            [accent[0], accent[1], accent[2], 0.45],
            if tokens.dark {
                tokens.text_primary
            } else {
                [0.98, 0.99, 1.0, 0.98]
            },
        )
    } else {
        (
            surface_fill(tokens, 0.15),
            hairline_color(tokens, 0.22),
            tokens.text_primary,
        )
    };
    let side_icon_col = [
        tokens.text_primary[0],
        tokens.text_primary[1],
        tokens.text_primary[2],
        tokens.text_primary[3] * 0.84,
    ];

    draw_glass_pill(ctx, play_r, play_h * 0.5, play_fill, play_border, 0.8);
    draw_media_glyph(ctx, d2d_factory, prev_r, MediaGlyph::Prev, side_icon_col);
    draw_media_glyph(
        ctx,
        d2d_factory,
        play_r,
        if is_playing { MediaGlyph::Pause } else { MediaGlyph::Play },
        play_icon_col,
    );
    draw_media_glyph(ctx, d2d_factory, next_r, MediaGlyph::Next, side_icon_col);

    hits.push(WidgetHit { rect: prev_r, action: WidgetHitAction::MediaPrev });
    hits.push(WidgetHit { rect: play_r, action: WidgetHitAction::MediaPlayPause });
    hits.push(WidgetHit { rect: next_r, action: WidgetHitAction::MediaNext });
}

#[allow(clippy::too_many_arguments)]
fn draw_album_artwork(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    radius: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    album_bmp: Option<&ID2D1Bitmap1>,
    is_playing: bool,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect[0],
            top: rect[1],
            right: rect[0] + rect[2],
            bottom: rect[1] + rect[3],
        },
        radiusX: radius,
        radiusY: radius,
    };

    if let Some(bmp) = album_bmp {
        let drawn_clipped = unsafe {
            let sz = bmp.GetSize();
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
            };
            let sx = rect[2] / sz.width.max(1.0);
            let sy = rect[3] / sz.height.max(1.0);
            let brush_props = D2D1_BRUSH_PROPERTIES {
                opacity: 1.0,
                transform: Matrix3x2 {
                    M11: sx,
                    M12: 0.0,
                    M21: 0.0,
                    M22: sy,
                    M31: rect[0],
                    M32: rect[1],
                },
            };
            if let Ok(brush) = ctx.CreateBitmapBrush(bmp, Some(&props), Some(&brush_props)) {
                ctx.FillRoundedRectangle(&rr, &brush);
                true
            } else {
                false
            }
        };
        if !drawn_clipped {
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&rr.rect),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        }
        draw_glass_pill(ctx, rect, radius, [0.0; 4], hairline_color(tokens, 0.20), 0.9);
        return;
    }

    // Cohesive translucent frosted glass tile matching the rest of the widgets
    let base_fill = surface_fill(tokens, if tokens.dark { 0.09 } else { 0.12 });
    draw_glass_pill(ctx, rect, radius, base_fill, [0.0; 4], 0.0);

    unsafe {
        let rt: &ID2D1RenderTarget = ctx;
        let (sheen_top, sheen_bot) = if tokens.oled_pure {
            (0.04, 0.01)
        } else if tokens.dark {
            (0.10, 0.02)
        } else {
            (0.34, 0.08)
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: d2d_color([1.0, 1.0, 1.0, sheen_top]),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: d2d_color([1.0, 1.0, 1.0, sheen_bot]),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
            let lg_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: rect[0], y: rect[1] },
                endPoint: D2D_POINT_2F { x: rect[0] + rect[2], y: rect[1] + rect[3] },
            };
            if let Ok(lg) = ctx.CreateLinearGradientBrush(&lg_props, None, &col) {
                ctx.FillRoundedRectangle(&rr, &lg);
            }
        }

        if is_playing {
            let wash = [accent[0], accent[1], accent[2], if tokens.oled_pure { 0.08 } else { 0.12 }];
            if let Ok(wash_brush) = ctx.CreateSolidColorBrush(&d2d_color(wash), None) {
                ctx.FillRoundedRectangle(&rr, &wash_brush);
            }
        }

        // Delicate etched concentric glass rings
        let cx = rect[0] + rect[2] * 0.5;
        let cy = rect[1] + rect[3] * 0.5;
        let disc_r = rect[2].min(rect[3]) * 0.37;
        for (frac, alpha) in [(0.88, 0.14), (0.56, 0.08)] {
            if let Ok(ring_brush) = ctx.CreateSolidColorBrush(&d2d_color(hairline_color(tokens, alpha)), None) {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: disc_r * frac,
                        radiusY: disc_r * frac,
                    },
                    &ring_brush,
                    0.85,
                    None,
                );
            }
        }
    }

    let note_sz = rect[2].min(rect[3]) * 0.42;
    draw_music_icon(
        ctx,
        d2d_factory,
        [
            rect[0] + (rect[2] - note_sz) * 0.5,
            rect[1] + (rect[3] - note_sz) * 0.5,
            note_sz,
            note_sz,
        ],
        if is_playing {
            tokens.text_primary
        } else {
            tokens.text_secondary
        },
    );
    draw_glass_pill(ctx, rect, radius, [0.0; 4], hairline_color(tokens, 0.20), 0.8);
}

fn draw_clock_calendar_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let subtle_divider = hairline_color(tokens, 0.08);

    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let clock_s = format!("{:02}:{:02}", st.wHour, st.wMinute);
    let weekday_s = weekday_name(st.wDayOfWeek);
    let date_s = format!("{} {}, {}", month_short_name(st.wMonth), st.wDay, st.wYear);

    draw_text(ctx, dwrite, &clock_s, [ix, iy - 4.0, iw * 0.54, 42.0], 35.0, 600, text_pri, false, false);
    draw_text(ctx, dwrite, weekday_s, [ix + iw * 0.48, iy + 3.0, iw * 0.52, 18.0], 12.0, 600, accent, true, false);
    draw_text(ctx, dwrite, &date_s, [ix + iw * 0.44, iy + 20.0, iw * 0.56, 17.0], 11.5, 500, text_sec, true, false);
    draw_hairline_h(ctx, ix, iy + 47.0, iw, subtle_divider);

    let days = ["M", "T", "W", "T", "F", "S", "S"];
    let cell_w = iw / 7.0;
    let header_y = iy + 55.0;
    let weekend_col = [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.65];
    for (i, d) in days.iter().enumerate() {
        let col = if i >= 5 { weekend_col } else { text_sec };
        draw_text_centered(ctx, dwrite, d, [ix + i as f32 * cell_w, header_y, cell_w, 18.0], 10.5, 600, col);
    }

    let dim = days_in_month(st.wYear as i32, st.wMonth as u32);
    let first_wd = weekday_mon0(st.wYear as i32, st.wMonth as i32, 1);
    let num_rows = (first_wd + dim as usize).div_ceil(7).clamp(4, 6) as f32;
    let grid_top = header_y + 22.0;
    let avail_h = (iy + ih - grid_top).max(100.0);
    let row_h = (avail_h / num_rows).clamp(24.0, 34.0);
    let grid_v_pad = ((avail_h - row_h * num_rows) * 0.5).max(0.0);

    for d in 1..=dim {
        let idx = first_wd + (d - 1) as usize;
        let col = idx % 7;
        let row = idx / 7;
        let cx = ix + col as f32 * cell_w;
        let cy = grid_top + grid_v_pad + row as f32 * row_h;
        let cr = [cx, cy, cell_w, row_h];
        let is_today = d == st.wDay as u32;
        if is_today {
            let pill_sz = (cell_w - 6.0).min(row_h - 4.0).clamp(22.0, 28.0);
            let pr = [
                cx + (cell_w - pill_sz) * 0.5,
                cy + (row_h - pill_sz) * 0.5,
                pill_sz,
                pill_sz,
            ];
            let pill_fill = if tokens.dark {
                [accent[0], accent[1], accent[2], 0.36]
            } else {
                [accent[0], accent[1], accent[2], 0.88]
            };
            let pill_border = [accent[0], accent[1], accent[2], 0.58];
            draw_glass_pill(ctx, pr, pill_sz * 0.5, pill_fill, pill_border, 0.8);
        }
        let day_col = if is_today {
            [0.98, 0.99, 1.0, 0.98]
        } else if col >= 5 {
            weekend_col
        } else {
            text_pri
        };
        draw_text_centered(ctx, dwrite, &d.to_string(), cr, 12.0, if is_today { 600 } else { 400 }, day_col);
    }
}

fn pt_in_widget_rect(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[allow(clippy::too_many_arguments)]
fn draw_todo_notes_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    todos: &[miniglass_core::config::TodoItem],
    note: &str,
    ui: TodoRenderState<'_>,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let line = hairline_color(tokens, 0.14);

    // Header: segmented Tasks | Notes switcher + right action buttons
    let pending_count = todos.iter().filter(|t| !t.done).count();
    let any_done = todos.iter().any(|t| t.done);
    let tasks_label = if pending_count > 0 {
        format!("Tasks · {pending_count}")
    } else {
        "Tasks".to_string()
    };

    let tab_container_w = (iw - 82.0).clamp(118.0, 152.0);
    let tab_container = [ix, iy, tab_container_w, 26.0];
    draw_glass_pill(ctx, tab_container, 9.0, surface_fill(tokens, 0.06), line, 0.65);
    let seg_w = (tab_container_w - 6.0) * 0.5;
    for (idx, (tab, lbl)) in [
        (TodoTab::Tasks, tasks_label.as_str()),
        (TodoTab::Notes, "Notes"),
    ]
    .into_iter()
    .enumerate()
    {
        let sr = [ix + 3.0 + idx as f32 * seg_w, iy + 3.0, seg_w, 20.0];
        let active = ui.tab == tab;
        let hov = pt_in_widget_rect(ui.cursor, sr);
        if active || hov {
            draw_glass_pill(
                ctx,
                sr,
                7.0,
                if active {
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.28 } else { 0.20 }]
                } else {
                    surface_fill(tokens, 0.08)
                },
                if active {
                    [accent[0], accent[1], accent[2], 0.44]
                } else {
                    [0.0; 4]
                },
                if active { 0.7 } else { 0.0 },
            );
        }
        draw_text_centered(
            ctx,
            dwrite,
            lbl,
            sr,
            10.2,
            if active { 600 } else { 500 },
            if active { text_pri } else { text_sec },
        );
        hits.push(WidgetHit {
            rect: sr,
            action: WidgetHitAction::TodoSelectTab(tab),
        });
    }

    match ui.tab {
        TodoTab::Tasks => {
            if any_done {
                let clear_r = [ix + iw - 74.0, iy + 2.0, 44.0, 22.0];
                let clear_hov = pt_in_widget_rect(ui.cursor, clear_r);
                draw_glass_pill(
                    ctx,
                    clear_r,
                    8.0,
                    surface_fill(tokens, if clear_hov { 0.14 } else { 0.07 }),
                    line,
                    0.65,
                );
                draw_text_centered(ctx, dwrite, "Clear", clear_r, 9.8, 600, text_sec);
                hits.push(WidgetHit {
                    rect: clear_r,
                    action: WidgetHitAction::TodoClearCompleted,
                });
            }

            let add_r = [ix + iw - 24.0, iy + 1.0, 24.0, 24.0];
            let add_hov = pt_in_widget_rect(ui.cursor, add_r);
            draw_glass_pill(
                ctx,
                add_r,
                12.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if tokens.dark {
                        if add_hov { 0.34 } else { 0.24 }
                    } else if add_hov {
                        0.26
                    } else {
                        0.16
                    },
                ],
                [accent[0], accent[1], accent[2], 0.36],
                0.7,
            );
            draw_plus_icon(
                ctx,
                d2d_factory,
                add_r,
                if tokens.dark { text_pri } else { accent },
            );
            hits.push(WidgetHit {
                rect: add_r,
                action: WidgetHitAction::TodoAdd,
            });

            // Task composer box
            let mut cur_y = iy + 34.0;
            let composer_r = [ix, cur_y, iw, 28.0];
            let comp_focused = ui.focus == TodoInputFocus::NewTaskText;
            draw_glass_pill(
                ctx,
                composer_r,
                9.0,
                surface_fill(tokens, if comp_focused { 0.10 } else { 0.05 }),
                if comp_focused { accent } else { line },
                if comp_focused { 1.0 } else { 0.65 },
            );
            let (comp_txt, comp_col) = if ui.draft_text.is_empty() && !comp_focused {
                (
                    "Add a task...".to_string(),
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.65],
                )
            } else if comp_focused {
                (format!("{}|", ui.draft_text), text_pri)
            } else {
                (ui.draft_text.to_string(), text_pri)
            };
            draw_text(
                ctx,
                dwrite,
                &comp_txt,
                [composer_r[0] + 10.0, composer_r[1] + 6.0, iw - 20.0, 17.0],
                11.5,
                400,
                comp_col,
                false,
                false,
            );
            hits.push(WidgetHit {
                rect: composer_r,
                action: WidgetHitAction::TodoFocusComposer,
            });
            cur_y += 34.0;

            let show_draft_chips = matches!(
                ui.focus,
                TodoInputFocus::NewTaskText | TodoInputFocus::NewTaskDeadline
            ) || ui.draft_deadline.is_some();
            if show_draft_chips {
                let today = local_date_ymd();
                let d_today = format_iso_date(today.0, today.1, today.2);
                let tmw = add_days_ymd(today.0, today.1, today.2, 1);
                let d_tmw = format_iso_date(tmw.0, tmw.1, tmw.2);
                let d3 = add_days_ymd(today.0, today.1, today.2, 3);
                let d_3 = format_iso_date(d3.0, d3.1, d3.2);
                let custom_focused = ui.focus == TodoInputFocus::NewTaskDeadline;
                let custom_active = ui.draft_deadline.is_some_and(|d| {
                    d != d_today && d != d_tmw && d != d_3
                });

                let chip_gap = 4.0;
                let chips_w = iw;
                let c_none_w = 48.0;
                let c_today_w = 46.0;
                let c_tmw_w = 42.0;
                let c_3d_w = 34.0;
                let c_cust_w = (chips_w - c_none_w - c_today_w - c_tmw_w - c_3d_w - chip_gap * 4.0)
                    .max(54.0);
                let mut cx = ix;
                let chips: [(&str, Option<String>, f32, bool); 4] = [
                    ("None", None, c_none_w, ui.draft_deadline.is_none() && !custom_focused),
                    (
                        "Today",
                        Some(d_today.clone()),
                        c_today_w,
                        ui.draft_deadline == Some(d_today.as_str()),
                    ),
                    (
                        "Tmw",
                        Some(d_tmw.clone()),
                        c_tmw_w,
                        ui.draft_deadline == Some(d_tmw.as_str()),
                    ),
                    (
                        "+3d",
                        Some(d_3.clone()),
                        c_3d_w,
                        ui.draft_deadline == Some(d_3.as_str()),
                    ),
                ];
                for (lbl, val, cw, active) in chips {
                    let cr = [cx, cur_y, cw, 20.0];
                    draw_glass_pill(
                        ctx,
                        cr,
                        7.0,
                        if active {
                            [accent[0], accent[1], accent[2], 0.24]
                        } else {
                            surface_fill(tokens, 0.05)
                        },
                        if active {
                            [accent[0], accent[1], accent[2], 0.48]
                        } else {
                            line
                        },
                        0.65,
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        lbl,
                        cr,
                        9.4,
                        if active { 600 } else { 500 },
                        if active { text_pri } else { text_sec },
                    );
                    hits.push(WidgetHit {
                        rect: cr,
                        action: WidgetHitAction::TodoSetDraftDeadline(val),
                    });
                    cx += cw + chip_gap;
                }

                let cust_r = [cx, cur_y, c_cust_w, 20.0];
                let cust_label = if custom_focused {
                    if ui.custom_deadline_buf.is_empty() {
                        "YYYY-MM-DD|".to_string()
                    } else {
                        format!("{}|", ui.custom_deadline_buf)
                    }
                } else if custom_active {
                    ui.draft_deadline.unwrap_or("Custom").to_string()
                } else {
                    "Date...".to_string()
                };
                draw_glass_pill(
                    ctx,
                    cust_r,
                    7.0,
                    if custom_focused || custom_active {
                        [accent[0], accent[1], accent[2], 0.22]
                    } else {
                        surface_fill(tokens, 0.05)
                    },
                    if custom_focused { accent } else { line },
                    if custom_focused { 0.95 } else { 0.65 },
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &cust_label,
                    cust_r,
                    9.2,
                    if custom_focused || custom_active { 600 } else { 500 },
                    if custom_focused || custom_active {
                        text_pri
                    } else {
                        text_sec
                    },
                );
                hits.push(WidgetHit {
                    rect: cust_r,
                    action: WidgetHitAction::TodoFocusDraftDeadlineCustom,
                });
                cur_y += 26.0;
            }

            draw_hairline_h(ctx, ix, cur_y, iw, hairline_color(tokens, 0.08));
            cur_y += 6.0;

            let list_h = (iy + ih - cur_y).max(40.0);
            if todos.is_empty() {
                *ui.max_scroll_y = 0.0;
                *ui.scroll_y = 0.0;
                draw_text_centered(
                    ctx,
                    dwrite,
                    "No tasks yet. Type above to add one.",
                    [ix, cur_y + 12.0, iw, 34.0],
                    11.5,
                    400,
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.72],
                );
                return;
            }

            let today = local_date_ymd();
            let editing_idx = match ui.focus {
                TodoInputFocus::EditTaskText(i) | TodoInputFocus::EditTaskDeadline(i) => Some(i),
                _ => None,
            };

            let row_gap = 6.0;
            let row_height_for = |idx: usize, t: &miniglass_core::config::TodoItem| -> f32 {
                if editing_idx == Some(idx) {
                    62.0
                } else if t.deadline.as_deref().is_some_and(|d| !d.trim().is_empty()) {
                    44.0
                } else {
                    34.0
                }
            };
            let total_h: f32 = todos
                .iter()
                .enumerate()
                .map(|(i, t)| row_height_for(i, t))
                .sum::<f32>()
                + (todos.len().saturating_sub(1) as f32) * row_gap;
            *ui.max_scroll_y = (total_h - list_h).max(0.0);
            *ui.scroll_y = (*ui.scroll_y).clamp(0.0, *ui.max_scroll_y);

            let clip_rect = D2D_RECT_F {
                left: ix - 2.0,
                top: cur_y - 2.0,
                right: ix + iw + 2.0,
                bottom: cur_y + list_h + 2.0,
            };
            unsafe {
                ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            let mut ty = cur_y - *ui.scroll_y;
            for (idx, t) in todos.iter().enumerate() {
                let rh = row_height_for(idx, t);
                let visible = ty + rh >= cur_y - 2.0 && ty <= cur_y + list_h + 2.0;
                let clickable = ty + rh >= cur_y && ty <= cur_y + list_h;
                if visible {
                    if editing_idx == Some(idx) {
                        let card = [ix, ty, iw, rh];
                        draw_glass_pill(
                            ctx,
                            card,
                            10.0,
                            surface_fill(tokens, 0.09),
                            [accent[0], accent[1], accent[2], 0.42],
                            0.85,
                        );
                        let edit_txt_focused = ui.focus == TodoInputFocus::EditTaskText(idx);
                        let edit_dl_focused = ui.focus == TodoInputFocus::EditTaskDeadline(idx);

                        let input_w = (iw - 60.0).max(80.0);
                        let input_r = [ix + 6.0, ty + 6.0, input_w, 24.0];
                        draw_glass_pill(
                            ctx,
                            input_r,
                            7.0,
                            surface_fill(tokens, 0.07),
                            if edit_txt_focused { accent } else { line },
                            if edit_txt_focused { 0.95 } else { 0.6 },
                        );
                        let etxt = if edit_txt_focused {
                            format!("{}|", ui.edit_text)
                        } else {
                            ui.edit_text.to_string()
                        };
                        draw_text(
                            ctx,
                            dwrite,
                            &etxt,
                            [input_r[0] + 8.0, input_r[1] + 4.0, input_w - 16.0, 16.0],
                            11.2,
                            400,
                            text_pri,
                            false,
                            false,
                        );
                        if clickable {
                            hits.push(WidgetHit {
                                rect: input_r,
                                action: WidgetHitAction::TodoFocusEditText(idx),
                            });
                        }

                        let ok_r = [ix + iw - 50.0, ty + 6.0, 21.0, 24.0];
                        draw_glass_pill(
                            ctx,
                            ok_r,
                            7.0,
                            [accent[0], accent[1], accent[2], 0.30],
                            [accent[0], accent[1], accent[2], 0.55],
                            0.75,
                        );
                        draw_text_centered(ctx, dwrite, "✓", ok_r, 11.0, 700, text_pri);
                        if clickable {
                            hits.push(WidgetHit {
                                rect: ok_r,
                                action: WidgetHitAction::TodoCommitEdit(idx),
                            });
                        }

                        let cancel_r = [ix + iw - 26.0, ty + 6.0, 20.0, 24.0];
                        draw_glass_pill(
                            ctx,
                            cancel_r,
                            7.0,
                            surface_fill(tokens, 0.08),
                            line,
                            0.65,
                        );
                        draw_text_centered(ctx, dwrite, "×", cancel_r, 11.5, 600, text_sec);
                        if clickable {
                            hits.push(WidgetHit {
                                rect: cancel_r,
                                action: WidgetHitAction::TodoCancelEdit,
                            });
                        }

                        // Deadline chips inside edit card
                        let d_today = format_iso_date(today.0, today.1, today.2);
                        let tmw = add_days_ymd(today.0, today.1, today.2, 1);
                        let d_tmw = format_iso_date(tmw.0, tmw.1, tmw.2);
                        let d3 = add_days_ymd(today.0, today.1, today.2, 3);
                        let d_3 = format_iso_date(d3.0, d3.1, d3.2);
                        let custom_active = ui.edit_deadline.is_some_and(|d| {
                            d != d_today && d != d_tmw && d != d_3
                        });

                        let chip_y = ty + 35.0;
                        let chip_gap = 4.0;
                        let inner_w = iw - 12.0;
                        let cw_none = 44.0;
                        let cw_today = 44.0;
                        let cw_tmw = 40.0;
                        let cw_3d = 32.0;
                        let cw_cust = (inner_w - cw_none - cw_today - cw_tmw - cw_3d - chip_gap * 4.0)
                            .max(48.0);
                        let mut cx = ix + 6.0;
                        for (lbl, val, cw, active) in [
                            ("None", None, cw_none, ui.edit_deadline.is_none() && !edit_dl_focused),
                            (
                                "Today",
                                Some(d_today.clone()),
                                cw_today,
                                ui.edit_deadline == Some(d_today.as_str()),
                            ),
                            (
                                "Tmw",
                                Some(d_tmw.clone()),
                                cw_tmw,
                                ui.edit_deadline == Some(d_tmw.as_str()),
                            ),
                            (
                                "+3d",
                                Some(d_3.clone()),
                                cw_3d,
                                ui.edit_deadline == Some(d_3.as_str()),
                            ),
                        ] {
                            let cr = [cx, chip_y, cw, 20.0];
                            draw_glass_pill(
                                ctx,
                                cr,
                                6.5,
                                if active {
                                    [accent[0], accent[1], accent[2], 0.26]
                                } else {
                                    surface_fill(tokens, 0.05)
                                },
                                if active {
                                    [accent[0], accent[1], accent[2], 0.45]
                                } else {
                                    line
                                },
                                0.6,
                            );
                            draw_text_centered(
                                ctx,
                                dwrite,
                                lbl,
                                cr,
                                9.0,
                                if active { 600 } else { 500 },
                                if active { text_pri } else { text_sec },
                            );
                            if clickable {
                                hits.push(WidgetHit {
                                    rect: cr,
                                    action: WidgetHitAction::TodoSetEditDeadline(val),
                                });
                            }
                            cx += cw + chip_gap;
                        }
                        let cust_r = [cx, chip_y, cw_cust, 20.0];
                        let cust_txt = if edit_dl_focused {
                            if ui.edit_deadline_buf.is_empty() {
                                "YYYY-MM-DD|".to_string()
                            } else {
                                format!("{}|", ui.edit_deadline_buf)
                            }
                        } else if custom_active {
                            ui.edit_deadline.unwrap_or("Custom").to_string()
                        } else {
                            "Date...".to_string()
                        };
                        draw_glass_pill(
                            ctx,
                            cust_r,
                            6.5,
                            if edit_dl_focused || custom_active {
                                [accent[0], accent[1], accent[2], 0.22]
                            } else {
                                surface_fill(tokens, 0.05)
                            },
                            if edit_dl_focused { accent } else { line },
                            if edit_dl_focused { 0.9 } else { 0.6 },
                        );
                        draw_text_centered(
                            ctx,
                            dwrite,
                            &cust_txt,
                            cust_r,
                            8.8,
                            if edit_dl_focused || custom_active { 600 } else { 500 },
                            if edit_dl_focused || custom_active {
                                text_pri
                            } else {
                                text_sec
                            },
                        );
                        if clickable {
                            hits.push(WidgetHit {
                                rect: cust_r,
                                action: WidgetHitAction::TodoFocusEditDeadlineCustom(idx),
                            });
                        }
                    } else {
                        let row = [ix, ty, iw, rh];
                        let row_hov = pt_in_widget_rect(ui.cursor, row);
                        draw_glass_pill(
                            ctx,
                            row,
                            9.0,
                            surface_fill(tokens, if row_hov { 0.08 } else { 0.04 }),
                            if row_hov { line } else { [0.0; 4] },
                            if row_hov { 0.6 } else { 0.0 },
                        );

                        let chk_r = [ix + 8.0, ty + 9.0, 16.0, 16.0];
                        draw_checkbox_icon(
                            ctx,
                            d2d_factory,
                            chk_r,
                            t.done,
                            accent,
                            hairline_color(tokens, 0.28),
                        );

                        let txt_x = ix + 31.0;
                        let txt_w = (iw - 58.0).max(40.0);
                        let txt_col = if t.done {
                            [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.70]
                        } else {
                            text_pri
                        };
                        let txt_y = if t.deadline.is_some() { ty + 5.0 } else { ty + 8.0 };
                        draw_text(
                            ctx,
                            dwrite,
                            &t.text,
                            [txt_x, txt_y, txt_w, 18.0],
                            12.0,
                            500,
                            txt_col,
                            false,
                            false,
                        );
                        if t.done {
                            let strike_w =
                                measure_text_width(dwrite, &t.text, 12.0, txt_w).clamp(12.0, txt_w);
                            draw_hairline_h(ctx, txt_x, txt_y + 9.5, strike_w, txt_col);
                        }

                        if let Some(raw_dl) = t.deadline.as_deref().filter(|d| !d.trim().is_empty())
                        {
                            let (dl_label, urgency) = classify_deadline(raw_dl, today);
                            let (bg, border, fg) = if t.done {
                                (
                                    surface_fill(tokens, 0.06),
                                    [0.0; 4],
                                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.72],
                                )
                            } else {
                                match urgency {
                                    DeadlineUrgency::Overdue => (
                                        [0.95, 0.36, 0.38, 0.20],
                                        [0.95, 0.40, 0.42, 0.48],
                                        [0.98, 0.62, 0.62, 0.98],
                                    ),
                                    DeadlineUrgency::Today => (
                                        [accent[0], accent[1], accent[2], 0.22],
                                        [accent[0], accent[1], accent[2], 0.45],
                                        text_pri,
                                    ),
                                    DeadlineUrgency::Soon | DeadlineUrgency::Normal => (
                                        surface_fill(tokens, 0.08),
                                        line,
                                        text_sec,
                                    ),
                                }
                            };
                            let badge_w = (measure_text_width(dwrite, &dl_label, 9.0, txt_w) + 14.0)
                                .clamp(44.0, txt_w);
                            let badge_r = [txt_x, ty + 24.0, badge_w, 15.0];
                            draw_glass_pill(ctx, badge_r, 6.0, bg, border, 0.65);
                            draw_text_centered(ctx, dwrite, &dl_label, badge_r, 8.8, 600, fg);
                        }

                        let del_r = [ix + iw - 25.0, ty + (rh - 20.0) * 0.5, 20.0, 20.0];
                        let del_hov = pt_in_widget_rect(ui.cursor, del_r);
                        if del_hov {
                            draw_glass_pill(
                                ctx,
                                del_r,
                                6.0,
                                [0.95, 0.38, 0.40, 0.22],
                                [0.95, 0.40, 0.42, 0.42],
                                0.6,
                            );
                        }
                        draw_text_centered(
                            ctx,
                            dwrite,
                            "×",
                            del_r,
                            12.0,
                            600,
                            if del_hov {
                                [0.98, 0.55, 0.56, 0.98]
                            } else {
                                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.72]
                            },
                        );

                        if clickable {
                            hits.push(WidgetHit {
                                rect: [txt_x, ty, (iw - 56.0).max(30.0), rh],
                                action: WidgetHitAction::TodoStartEdit(idx),
                            });
                            hits.push(WidgetHit {
                                rect: [ix, ty, 28.0, rh],
                                action: WidgetHitAction::TodoToggle(idx),
                            });
                            hits.push(WidgetHit {
                                rect: del_r,
                                action: WidgetHitAction::TodoDelete(idx),
                            });
                        }
                    }
                }
                ty += rh + row_gap;
            }

            unsafe {
                ctx.PopAxisAlignedClip();
            }
        }
        TodoTab::Notes => {
            *ui.max_scroll_y = 0.0;
            *ui.scroll_y = 0.0;
            if !note.is_empty() {
                let clear_r = [ix + iw - 48.0, iy + 2.0, 48.0, 22.0];
                let clear_hov = pt_in_widget_rect(ui.cursor, clear_r);
                draw_glass_pill(
                    ctx,
                    clear_r,
                    8.0,
                    surface_fill(tokens, if clear_hov { 0.14 } else { 0.07 }),
                    line,
                    0.65,
                );
                draw_text_centered(ctx, dwrite, "Clear", clear_r, 9.8, 600, text_sec);
                hits.push(WidgetHit {
                    rect: clear_r,
                    action: WidgetHitAction::NoteClear,
                });
            }

            let note_top = iy + 34.0;
            let note_h = (iy + ih - note_top).max(60.0);
            let note_r = [ix, note_top, iw, note_h];
            let note_focused = ui.focus == TodoInputFocus::QuickNote;
            draw_glass_pill(
                ctx,
                note_r,
                12.0,
                surface_fill(tokens, if note_focused { 0.09 } else { 0.05 }),
                if note_focused { accent } else { line },
                if note_focused { 1.0 } else { 0.65 },
            );

            let (note_display, note_col) = if note.is_empty() && !note_focused {
                (
                    "Click to write a note...".to_string(),
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.65],
                )
            } else if note_focused {
                (format!("{note}|"), text_pri)
            } else {
                (
                    note.to_string(),
                    [text_pri[0], text_pri[1], text_pri[2], text_pri[3] * 0.90],
                )
            };
            draw_text(
                ctx,
                dwrite,
                &note_display,
                [note_r[0] + 10.0, note_r[1] + 9.0, note_r[2] - 20.0, note_r[3] - 18.0],
                12.0,
                400,
                note_col,
                false,
                true,
            );
            hits.push(WidgetHit {
                rect: note_r,
                action: WidgetHitAction::NoteFocus,
            });
        }
    }
}

fn draw_calculator_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    calc: &CalcState,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let subtle_divider = hairline_color(tokens, 0.07);

    if let (Some(a), Some(op)) = (calc.acc, calc.pending_op) {
        let expr = format!("{} {}", format_calc_num(a), op);
        draw_text(ctx, dwrite, &expr, [ix + 4.0, iy - 3.0, iw - 8.0, 15.0], 11.0, 500, text_sec, true, false);
    }
    let disp_size = if calc.display.len() > 10 {
        22.0
    } else if calc.display.len() > 7 {
        26.0
    } else {
        31.0
    };
    draw_text(ctx, dwrite, &calc.display, [ix + 4.0, iy + 8.0, iw - 8.0, 36.0], disp_size, 600, text_pri, true, false);
    draw_hairline_h(ctx, ix, iy + 52.0, iw, subtle_divider);

    let keys = [
        ["7", "8", "9", "÷"],
        ["4", "5", "6", "×"],
        ["1", "2", "3", "-"],
        ["C", "0", "=", "+"],
    ];
    let gap = 8.0;
    let grid_y = iy + 61.0;
    let bw = (iw - gap * 3.0) / 4.0;
    let bh = ((ih - 61.0) - gap * 3.0) / 4.0;
    let key_sz = bw.min(bh + 4.0);
    let radius = (key_sz.min(bh) * 0.48).max(10.0);

    for (r_idx, row) in keys.iter().enumerate() {
        for (c_idx, lbl) in row.iter().enumerate() {
            let cell_x = ix + c_idx as f32 * (bw + gap);
            let cell_y = grid_y + r_idx as f32 * (bh + gap);
            let kw = bw.min(bh + 6.0);
            let kr = [cell_x + (bw - kw) * 0.5, cell_y, kw, bh];

            let is_eq = *lbl == "=";
            let is_op = matches!(*lbl, "÷" | "×" | "-" | "+");
            let is_clear = *lbl == "C";
            let is_active_op = is_op && calc.pending_op.map(|c| c.to_string()).as_deref() == Some(*lbl);

            let (fill, key_txt_col, font_sz, weight) = if is_eq {
                (
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.72 } else { 0.90 }],
                    [0.98, 0.99, 1.0, 0.98],
                    18.0,
                    600,
                )
            } else if is_op {
                (
                    [accent[0], accent[1], accent[2], if is_active_op { 0.40 } else { 0.18 }],
                    if tokens.dark { text_pri } else { accent },
                    18.0,
                    500,
                )
            } else if is_clear {
                (
                    surface_fill(tokens, 0.14),
                    [text_pri[0], text_pri[1], text_pri[2], text_pri[3] * 0.86],
                    14.5,
                    600,
                )
            } else {
                (surface_fill(tokens, 0.08), text_pri, 16.5, 500)
            };

            draw_glass_pill(ctx, kr, radius, fill, [0.0; 4], 0.0);
            draw_text_centered(ctx, dwrite, lbl, kr, font_sz, weight, key_txt_col);
            hits.push(WidgetHit {
                rect: [cell_x, cell_y, bw, bh],
                action: WidgetHitAction::CalcButton((*lbl).into()),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_timer_stopwatch_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    timer: &TimerState,
    edit_mode: bool,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;

    let dot_col = if timer.running {
        accent
    } else {
        [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.45]
    };
    draw_glass_pill(ctx, [ix, iy + 6.0, 7.0, 7.0], 3.5, dot_col, [0.0; 4], 0.0);
    draw_text(
        ctx,
        dwrite,
        if timer.is_stopwatch { "Stopwatch" } else { "Focus Timer" },
        [ix + 13.0, iy, iw - (if edit_mode { 40.0 } else { 14.0 }), 20.0],
        13.0,
        600,
        text_sec,
        false,
        false,
    );

    let secs = if timer.is_stopwatch {
        timer.elapsed_secs as u64
    } else {
        timer.remaining_secs.ceil().max(0.0) as u64
    };
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let readout = if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    };
    let font_sz = if h > 0 { 32.0 } else { 42.0 };
    if timer.is_stopwatch {
        draw_text_centered(
            ctx,
            dwrite,
            &readout,
            [ix, iy + 22.0, iw, 54.0],
            font_sz,
            600,
            text_pri,
        );
    } else {
        let step_sz = 26.0;
        let minus_r = [ix + 4.0, iy + 36.0, step_sz, step_sz];
        let plus_r = [ix + iw - step_sz - 4.0, iy + 36.0, step_sz, step_sz];
        let step_fill = surface_fill(tokens, 0.09);
        let step_line = hairline_color(tokens, 0.14);
        draw_glass_pill(ctx, minus_r, step_sz * 0.5, step_fill, step_line, 0.65);
        draw_glass_pill(ctx, plus_r, step_sz * 0.5, step_fill, step_line, 0.65);
        draw_text_centered(ctx, dwrite, "-", minus_r, 15.0, 600, text_pri);
        draw_text_centered(ctx, dwrite, "+", plus_r, 14.0, 600, text_pri);
        hits.push(WidgetHit {
            rect: minus_r,
            action: WidgetHitAction::TimerAdjustSecs(-60),
        });
        hits.push(WidgetHit {
            rect: plus_r,
            action: WidgetHitAction::TimerAdjustSecs(60),
        });
        draw_text_centered(
            ctx,
            dwrite,
            &readout,
            [ix + step_sz + 6.0, iy + 22.0, (iw - (step_sz + 6.0) * 2.0).max(80.0), 54.0],
            font_sz,
            600,
            text_pri,
        );
    }

    let btn_y = iy + 84.0;
    let bw = (iw - 10.0) * 0.5;
    let b1 = [ix, btn_y, bw, 32.0];
    let b2 = [ix + bw + 10.0, btn_y, bw, 32.0];
    let start_fill = [accent[0], accent[1], accent[2], if tokens.dark { 0.42 } else { 0.88 }];
    draw_glass_pill(ctx, b1, 16.0, start_fill, [0.0; 4], 0.0);
    draw_glass_pill(ctx, b2, 16.0, surface_fill(tokens, 0.08), [0.0; 4], 0.0);
    draw_text_centered(ctx, dwrite, if timer.running { "Pause" } else { "Start" }, b1, 12.5, 600, [0.98, 0.99, 1.0, 0.98]);
    draw_text_centered(ctx, dwrite, "Reset", b2, 12.5, 500, text_pri);
    hits.push(WidgetHit { rect: b1, action: WidgetHitAction::TimerStartPause });
    hits.push(WidgetHit { rect: b2, action: WidgetHitAction::TimerReset });

    let py = (btn_y + 42.0).min(iy + ih - 28.0);
    let pw = (iw - 18.0) / 4.0;
    let presets = [
        ("5m", 5u64, !timer.is_stopwatch && (timer.total_secs - 300.0).abs() < 1.0),
        ("15m", 15u64, !timer.is_stopwatch && (timer.total_secs - 900.0).abs() < 1.0),
        ("25m", 25u64, !timer.is_stopwatch && (timer.total_secs - 1500.0).abs() < 1.0),
        ("Stopwatch", 0u64, timer.is_stopwatch),
    ];
    for (idx, (lbl, mins, active)) in presets.into_iter().enumerate() {
        let pr = [ix + idx as f32 * (pw + 6.0), py, pw, 26.0];
        let p_fill = if active {
            [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }]
        } else {
            surface_fill(tokens, 0.05)
        };
        let p_col = if active { text_pri } else { text_sec };
        draw_glass_pill(ctx, pr, 13.0, p_fill, [0.0; 4], 0.0);
        draw_text_centered(ctx, dwrite, lbl, pr, 10.5, if active { 600 } else { 500 }, p_col);
        hits.push(WidgetHit { rect: pr, action: WidgetHitAction::TimerPreset(mins) });
    }
}

fn draw_system_monitor_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let track_fill = surface_fill(tokens, 0.08);

    draw_text(ctx, dwrite, "System Telemetry", [ix, iy, iw * 0.58, 20.0], 14.0, 600, text_pri, false, false);
    let net_label = format!("Net {:.0} KB/s", hw.net_kb_per_sec);
    let net_pill = [ix + iw - 92.0, iy, 92.0, 19.0];
    draw_glass_pill(ctx, net_pill, 9.5, surface_fill(tokens, 0.07), [0.0; 4], 0.0);
    draw_text_centered(ctx, dwrite, &net_label, net_pill, 10.0, 500, text_sec);
    draw_hairline_h(ctx, ix, iy + 25.0, iw, hairline_color(tokens, 0.07));

    let rows = [
        ("CPU", hw.cpu_percent, format!("{:.0}%", hw.cpu_percent)),
        ("RAM", hw.ram_percent, format!("{:.1} / {:.0} GB", hw.ram_used_gb, hw.ram_total_gb)),
        (
            "GPU",
            hw.gpu_percent.unwrap_or(0.0),
            match (hw.gpu_percent, hw.gpu_temp_c) {
                (Some(g), Some(t)) => format!("{:.0}% · {}°C", g, t),
                _ => "N/A".into(),
            },
        ),
        ("Disk", hw.disk_percent, format!("{:.0}%", hw.disk_percent)),
    ];

    let mut ry = iy + 34.0;
    let row_step = ((ih - 34.0) / 4.0).clamp(27.0, 36.0);
    for (lbl, pct, val) in rows {
        let bar_col = if pct >= 85.0 {
            [0.96, 0.45, 0.36, 0.96]
        } else {
            accent
        };
        draw_text(ctx, dwrite, lbl, [ix, ry, 50.0, 16.0], 11.5, 600, text_sec, false, false);
        draw_text(ctx, dwrite, &val, [ix + 52.0, ry, iw - 52.0, 16.0], 11.5, 600, text_pri, true, false);
        draw_glowing_progress_bar(ctx, [ix, ry + 18.0, iw, 4.5], pct / 100.0, track_fill, bar_col, false);
        ry += row_step;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_battery_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    inner: [f32; 4],
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    battery: &BatterySnapshot,
    time_sec: f32,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let soft = surface_fill(tokens, 0.08);
    let line = hairline_color(tokens, 0.14);

    draw_text(
        ctx,
        dwrite,
        "PERIPHERALS",
        [ix, iy + 2.0, iw - 74.0, 16.0],
        10.5,
        600,
        text_sec,
        false,
        false,
    );
    let ref_r = [ix + iw - 64.0, iy, 64.0, 19.0];
    draw_glass_pill(ctx, ref_r, 9.5, surface_fill(tokens, 0.08), line, 0.65);
    draw_text_centered(ctx, dwrite, "Refresh", ref_r, 9.6, 600, text_pri);
    hits.push(WidgetHit {
        rect: ref_r,
        action: WidgetHitAction::BatteryRefresh,
    });
    draw_hairline_h(ctx, ix, iy + 25.0, iw, hairline_color(tokens, 0.07));

    if !cfg.battery.enabled {
        draw_text_centered(
            ctx,
            dwrite,
            "Peripheral Batteries disabled in Settings",
            [ix, iy + 34.0, iw, (ih - 34.0).max(28.0)],
            11.0,
            500,
            text_sec,
        );
        return;
    }

    let visible = cfg.battery.visible_sorted_devices(&battery.devices);
    if visible.is_empty() {
        draw_text_centered(
            ctx,
            dwrite,
            "No wireless devices connected",
            [ix, iy + 34.0, iw, (ih - 34.0).max(28.0)],
            11.2,
            500,
            text_sec,
        );
        return;
    }

    let pulse = (time_sec * 4.2).sin() * 0.5 + 0.5;
    let avail_h = (ih - 32.0).max(40.0);
    let max_cards = ((avail_h / 42.0).floor() as usize).clamp(1, 6);
    let shown = visible.len().min(max_cards);
    let gap = 7.0;
    let card_h = ((avail_h - gap * (shown.saturating_sub(1) as f32)) / shown as f32).clamp(36.0, 74.0);
    let show_sparkline = card_h >= 62.0;

    let mut cy = iy + 32.0;
    for dev in visible.iter().take(shown) {
        let cr = [ix, cy, iw, card_h];
        draw_glass_pill(ctx, cr, 10.0, soft, line, 0.65);

        let (low_th, crit_th) = cfg.battery.get_device_thresholds(&dev.id);
        let status_col = battery_status_color(
            dev.percentage,
            dev.is_charging,
            dev.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse,
        );
        let display_name = cfg.battery.get_device_display_name(&dev.id, &dev.name);

        draw_peripheral_icon(
            ctx,
            d2d_factory,
            [ix + 8.0, cy + 8.0, 18.0, 18.0],
            dev.device_type,
            if dev.is_asleep && !dev.is_charging { text_sec } else { text_pri },
        );
        draw_text(
            ctx,
            dwrite,
            display_name,
            [ix + 32.0, cy + 6.0, (iw - 118.0).max(40.0), 16.0],
            11.2,
            600,
            text_pri,
            false,
            true,
        );
        let sub = if dev.is_charging {
            match dev.estimated_minutes_left {
                Some(m) if dev.percentage < 100 => format!("Charging · {}", format_estimated_time(m)),
                _ => "Charging".into(),
            }
        } else if dev.is_asleep {
            "Asleep · Zzz".into()
        } else if let Some(m) = dev.estimated_minutes_left {
            format!("{} left", format_estimated_time(m))
        } else {
            dev.source.display_name().into()
        };
        draw_text(
            ctx,
            dwrite,
            &sub,
            [ix + 32.0, cy + 21.0, (iw - 118.0).max(40.0), 14.0],
            9.2,
            400,
            text_sec,
            false,
            true,
        );

        let meter_x = ix + iw - 78.0;
        draw_battery_meter(
            ctx,
            d2d_factory,
            [meter_x, cy + 12.0, 22.0, 11.0],
            dev.percentage,
            dev.is_charging,
            dev.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse,
        );
        if dev.is_charging {
            draw_charging_bolt_icon(
                ctx,
                d2d_factory,
                [meter_x + 24.0, cy + 12.0, 9.0, 11.0],
                status_col,
            );
        }
        draw_text(
            ctx,
            dwrite,
            &format!("{}%", dev.percentage),
            [ix + iw - 44.0, cy + 9.0, 36.0, 16.0],
            11.2,
            700,
            status_col,
            true,
            false,
        );

        if show_sparkline {
            if let Some(pts) = battery.history.get(&dev.id) {
                if pts.len() >= 2 {
                    draw_battery_sparkline(
                        ctx,
                        d2d_factory,
                        [ix + 8.0, cy + 38.0, iw - 16.0, card_h - 44.0],
                        pts,
                        status_col,
                        tokens,
                    );
                }
            }
        }

        cy += card_h + gap;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_edit_chrome(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    pad: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hits: &mut Vec<WidgetHit>,
) {
    draw_glass_pill(
        ctx,
        [pad, pad, dip_w - pad * 2.0, dip_h - pad * 2.0],
        tokens.corner_radius.min((dip_w - pad * 2.0).min(dip_h - pad * 2.0) * 0.45),
        [0.0; 4],
        [accent[0], accent[1], accent[2], 0.72],
        1.4,
    );
    let close_r = [dip_w - pad - 28.0, pad + 6.0, 22.0, 22.0];
    draw_glass_pill(ctx, close_r, 11.0, [0.88, 0.26, 0.32, 0.90], [0.0; 4], 0.0);
    draw_close_icon(ctx, d2d_factory, close_r, [1.0; 4]);
    hits.push(WidgetHit { rect: close_r, action: WidgetHitAction::CloseWidget });

    let res_r = [dip_w - pad - 22.0, dip_h - pad - 22.0, 16.0, 16.0];
    draw_resize_grip(ctx, d2d_factory, res_r, [accent[0], accent[1], accent[2], 0.85]);
    hits.push(WidgetHit { rect: res_r, action: WidgetHitAction::ResizeCorner });
}

fn draw_glowing_progress_bar(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    progress: f32,
    track: [f32; 4],
    fill: [f32; 4],
    show_knob: bool,
) {
    let r = (rect[3] * 0.5).max(1.0);
    draw_glass_pill(ctx, rect, r, track, [0.0; 4], 0.0);
    let p = progress.clamp(0.0, 1.0);
    let filled_w = if p > 0.005 {
        let w = (rect[2] * p).max(rect[3]);
        draw_glass_pill(
            ctx,
            [rect[0], rect[1] - 1.5, w, rect[3] + 3.0],
            r + 1.5,
            [fill[0], fill[1], fill[2], 0.22],
            [0.0; 4],
            0.0,
        );
        draw_glass_pill(ctx, [rect[0], rect[1], w, rect[3]], r, fill, [0.0; 4], 0.0);
        w
    } else {
        0.0
    };
    if show_knob {
        let kd = (rect[3] + 4.0).clamp(6.5, 9.0);
        let kx = (rect[0] + filled_w - kd * 0.5).clamp(rect[0], rect[0] + rect[2] - kd);
        let ky = rect[1] + (rect[3] - kd) * 0.5;
        draw_glass_pill(ctx, [kx, ky, kd, kd], kd * 0.5, [0.98, 0.99, 1.0, 0.96], [0.0; 4], 0.0);
    }
}

fn draw_plus_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let arm = (rect[2].min(rect[3]) * 0.23).max(3.5);
    unsafe {
        let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) else {
            return;
        };
        let Ok(stroke) = d2d_factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        ) else {
            return;
        };
        ctx.DrawLine(D2D_POINT_2F { x: cx - arm, y: cy }, D2D_POINT_2F { x: cx + arm, y: cy }, &brush, 1.6, &stroke);
        ctx.DrawLine(D2D_POINT_2F { x: cx, y: cy - arm }, D2D_POINT_2F { x: cx, y: cy + arm }, &brush, 1.6, &stroke);
    }
}

fn draw_resize_grip(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let x1 = rect[0] + rect[2] - 2.0;
    let y1 = rect[1] + rect[3] - 2.0;
    unsafe {
        let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) else {
            return;
        };
        let Ok(stroke) = d2d_factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        ) else {
            return;
        };
        ctx.DrawLine(D2D_POINT_2F { x: x1 - 9.0, y: y1 }, D2D_POINT_2F { x: x1, y: y1 - 9.0 }, &brush, 1.6, &stroke);
        ctx.DrawLine(D2D_POINT_2F { x: x1 - 4.5, y: y1 }, D2D_POINT_2F { x: x1, y: y1 - 4.5 }, &brush, 1.6, &stroke);
    }
}

fn draw_equalizer_bars(ctx: &ID2D1DeviceContext, rect: [f32; 4], color: [f32; 4]) {
    let bw = 2.6;
    let gap = 2.2;
    let heights = [rect[3] * 0.58, rect[3], rect[3] * 0.72];
    for (i, h) in heights.into_iter().enumerate() {
        let bx = rect[0] + i as f32 * (bw + gap);
        let by = rect[1] + (rect[3] - h);
        draw_glass_pill(ctx, [bx, by, bw, h], 1.3, color, [0.0; 4], 0.0);
    }
}

fn measure_text_width(dwrite: &IDWriteFactory, text: &str, size: f32, max_w: f32) -> f32 {
    unsafe {
        let Ok(fmt) = dwrite
            .CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )
            .or_else(|_| {
                dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )
            })
        else {
            return max_w * 0.5;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, max_w, 24.0) else {
            return max_w * 0.5;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.width
        } else {
            max_w * 0.5
        }
    }
}

fn adjust_widget_timer_secs(timer: &mut TimerState, delta_secs: i64) {
    if timer.running {
        let next = (timer.remaining_secs as i64 + delta_secs).clamp(60, 99 * 3600) as f32;
        timer.remaining_secs = next;
        if next > timer.total_secs {
            timer.total_secs = next;
        }
    } else {
        let cur = timer.total_secs.round().max(0.0) as i64;
        let next = (cur + delta_secs).clamp(60, 99 * 3600) as f32;
        timer.total_secs = next;
        timer.remaining_secs = next;
    }
}

fn format_mm_ss(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn format_calc_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.4}", v)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

fn weekday_name(dow: u16) -> &'static str {
    match dow {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        6 => "Saturday",
        _ => "",
    }
}

fn month_short_name(m: u16) -> &'static str {
    match m {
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
        12 => "Dec",
        _ => "",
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

fn next_todo_id(todos: &[miniglass_core::config::TodoItem]) -> String {
    let max_n = todos
        .iter()
        .filter_map(|t| {
            t.id.strip_prefix("t-")
                .or_else(|| t.id.strip_prefix('t'))
                .and_then(|s| s.parse::<usize>().ok())
        })
        .max()
        .unwrap_or(0);
    format!("t-{}", max_n + 1)
}

fn resolve_deadline_value(preset: Option<&str>, custom_buf: &str) -> Option<String> {
    let from_preset = preset.map(str::trim).filter(|s| !s.is_empty());
    if let Some(p) = from_preset {
        return Some(p.to_string());
    }
    let from_buf = custom_buf.trim();
    if from_buf.is_empty() {
        None
    } else {
        Some(from_buf.to_string())
    }
}

fn local_date_ymd() -> (i32, u32, u32) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (i32::from(st.wYear), u32::from(st.wMonth), u32::from(st.wDay))
}

fn format_iso_date(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn add_days_ymd(mut year: i32, mut month: u32, mut day: u32, delta_days: i32) -> (i32, u32, u32) {
    let mut rem = delta_days;
    while rem > 0 {
        let dim = days_in_month(year, month);
        if day < dim {
            day += 1;
        } else {
            day = 1;
            if month < 12 {
                month += 1;
            } else {
                month = 1;
                year += 1;
            }
        }
        rem -= 1;
    }
    while rem < 0 {
        if day > 1 {
            day -= 1;
        } else {
            if month > 1 {
                month -= 1;
            } else {
                month = 12;
                year -= 1;
            }
            day = days_in_month(year, month);
        }
        rem += 1;
    }
    (year, month, day)
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let m = i64::from(m);
    let d = i64::from(d);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_iso_ymd(raw: &str) -> Option<(i32, u32, u32, &str)> {
    let s = raw.trim();
    if s.len() < 10 {
        return None;
    }
    let (date_part, rest) = s.split_at(10);
    let mut parts = date_part.split('-');
    let y = parts.next()?.parse::<i32>().ok()?;
    let m = parts.next()?.parse::<u32>().ok()?;
    let d = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some((y, m, d, rest))
}

fn classify_deadline(raw: &str, today: (i32, u32, u32)) -> (String, DeadlineUrgency) {
    let trimmed = raw.trim();
    if let Some((y, m, d, suffix)) = parse_iso_ymd(trimmed) {
        let diff = days_from_civil(y, m, d) - days_from_civil(today.0, today.1, today.2);
        let time_suffix = suffix.trim();
        let mname = month_short_name(m as u16);
        if diff < -1 {
            return (format!("Overdue · {mname} {d}"), DeadlineUrgency::Overdue);
        }
        if diff == -1 {
            let lbl = if time_suffix.is_empty() {
                "Yesterday".to_string()
            } else {
                format!("Yesterday {time_suffix}")
            };
            return (lbl, DeadlineUrgency::Overdue);
        }
        if diff == 0 {
            let lbl = if time_suffix.is_empty() {
                "Today".to_string()
            } else {
                format!("Today {time_suffix}")
            };
            return (lbl, DeadlineUrgency::Today);
        }
        if diff == 1 {
            let lbl = if time_suffix.is_empty() {
                "Tomorrow".to_string()
            } else {
                format!("Tomorrow {time_suffix}")
            };
            return (lbl, DeadlineUrgency::Soon);
        }
        let lbl = if time_suffix.is_empty() {
            format!("{mname} {d}")
        } else {
            format!("{mname} {d} {time_suffix}")
        };
        return (lbl, DeadlineUrgency::Normal);
    }
    (trimmed.to_string(), DeadlineUrgency::Normal)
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

#[cfg(test)]
mod tests {
    use super::*;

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
        ctrl.pending_events.push(WidgetEvent::ToggleEditMode { enabled: true });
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
        let today = (2026, 12, 8);
        assert_eq!(add_days_ymd(2026, 12, 30, 3), (2027, 1, 2));
        assert_eq!(add_days_ymd(2024, 2, 28, 1), (2024, 2, 29));
        assert_eq!(
            classify_deadline("2026-12-06", today),
            ("Overdue · Dec 6".into(), DeadlineUrgency::Overdue)
        );
        assert_eq!(
            classify_deadline("2026-12-07", today),
            ("Yesterday".into(), DeadlineUrgency::Overdue)
        );
        assert_eq!(
            classify_deadline("2026-12-08 18:00", today),
            ("Today 18:00".into(), DeadlineUrgency::Today)
        );
        assert_eq!(
            classify_deadline("2026-12-09", today),
            ("Tomorrow".into(), DeadlineUrgency::Soon)
        );
        assert_eq!(
            classify_deadline("2026-12-14", today),
            ("Dec 14".into(), DeadlineUrgency::Normal)
        );
        assert_eq!(
            classify_deadline("Fri 17:00", today),
            ("Fri 17:00".into(), DeadlineUrgency::Normal)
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
}
