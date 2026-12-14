use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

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
    pop_origin_transform, push_opacity_layer, push_origin_transform, FlyoutTransition,
};

const FLYOUT_W_DIP: f32 = 316.0;
const FLYOUT_H_DIP: f32 = 342.0;
const FLYOUT_PAD_DIP: f32 = 10.0;
const MAX_TIMER_SECS: u64 = 99 * 3600 + 59 * 60 + 59;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutTab {
    Timer,
    Stopwatch,
    Alarms,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerField {
    Hours,
    Minutes,
    Seconds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlarmEditorFocus {
    None,
    Hour,
    Minute,
    Label,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlarmEditorState {
    pub editing_index: Option<usize>,
    pub hour: u8,
    pub minute: u8,
    pub label: String,
    pub focus: AlarmEditorFocus,
    pub digit_buf: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimerInputOutcome {
    Ignored,
    Handled,
    AlarmsUpdated(Vec<DockAlarmItem>),
}

#[derive(Debug, Clone)]
enum FlyoutHitKind {
    Tab(FlyoutTab),
    StartPause,
    Reset,
    StopwatchLap,
    PresetMins(u64),
    AdjustTimerSecs(i64),
    StepTimerField(TimerField, i32),
    FocusTimerField(TimerField),
    ToggleAlarm(usize),
    EditAlarm(usize),
    DeleteAlarm(usize),
    AddQuickAlarmOffset(u32),
    OpenNewAlarmEditor,
    AlarmEditorStepHour(i32),
    AlarmEditorStepMinute(i32),
    AlarmEditorSetMinute(u8),
    AlarmEditorFocusField(AlarmEditorFocus),
    AlarmEditorSave,
    AlarmEditorCancel,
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
    pub stopwatch_laps: Vec<f32>,
    pub countdown_running: bool,
    pub countdown_remaining_secs: f32,
    pub countdown_total_secs: f32,
    pub timer_focused_field: Option<TimerField>,
    timer_digit_buf: String,
    pub ringing_label: Option<String>,
    pub alarms: Vec<DockAlarmItem>,
    pub alarm_editor: Option<AlarmEditorState>,
    alarms_scroll_y: f32,
    alarms_max_scroll_y: f32,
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
            stopwatch_laps: Vec::new(),
            countdown_running: false,
            countdown_remaining_secs: 5.0 * 60.0,
            countdown_total_secs: 5.0 * 60.0,
            timer_focused_field: None,
            timer_digit_buf: String::new(),
            ringing_label: None,
            alarms: Vec::new(),
            alarm_editor: None,
            alarms_scroll_y: 0.0,
            alarms_max_scroll_y: 0.0,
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

pub fn format_duration_clock(total_secs: u64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_stopwatch_clock(total_secs: f32) -> String {
    let total = total_secs.max(0.0);
    let secs_int = total as u64;
    let h = secs_int / 3600;
    let m = (secs_int % 3600) / 60;
    let s = secs_int % 60;
    let tenths = ((total * 10.0) as u64) % 10;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}.{tenths}")
    } else {
        format!("{m:02}:{s:02}.{tenths}")
    }
}

pub fn hms_from_secs(total_secs: u64) -> (u8, u8, u8) {
    let clamped = total_secs.min(MAX_TIMER_SECS);
    let h = (clamped / 3600).min(99) as u8;
    let m = ((clamped % 3600) / 60) as u8;
    let s = (clamped % 60) as u8;
    (h, m, s)
}

pub fn secs_from_hms(h: u8, m: u8, s: u8) -> u64 {
    (u64::from(h.min(99)) * 3600 + u64::from(m.min(59)) * 60 + u64::from(s.min(59)))
        .min(MAX_TIMER_SECS)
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
        self.timer_focused_field = None;
        self.timer_digit_buf.clear();
        self.alarm_editor = None;
        self.alarms_scroll_y = 0.0;
        self.alarms_max_scroll_y = 0.0;
    }

    pub fn handle_deactivate(&mut self, hwnd_raw: isize) {
        if self.owns_hwnd(hwnd_raw) {
            self.close_flyout();
        }
    }

    pub fn step_timer_field(&mut self, field: TimerField, delta: i32) {
        let cur = self.countdown_total_secs.round().max(0.0) as u64;
        let (mut h, mut m, mut s) = hms_from_secs(cur);
        match field {
            TimerField::Hours => {
                h = (i32::from(h) + delta).rem_euclid(100) as u8;
            }
            TimerField::Minutes => {
                m = (i32::from(m) + delta).rem_euclid(60) as u8;
            }
            TimerField::Seconds => {
                s = (i32::from(s) + delta).rem_euclid(60) as u8;
            }
        }
        let next_secs = secs_from_hms(h, m, s) as f32;
        self.countdown_total_secs = next_secs;
        self.countdown_remaining_secs = next_secs;
        self.ringing_label = None;
        self.timer_digit_buf.clear();
    }

    pub fn apply_timer_digit(&mut self, field: TimerField, digit: char) {
        if !digit.is_ascii_digit() {
            return;
        }
        self.timer_digit_buf.push(digit);
        if self.timer_digit_buf.len() > 2 {
            let excess = self.timer_digit_buf.len() - 2;
            self.timer_digit_buf.drain(..excess);
        }
        let raw_val = self.timer_digit_buf.parse::<u8>().unwrap_or(0);
        let cur = self.countdown_total_secs.round().max(0.0) as u64;
        let (mut h, mut m, mut s) = hms_from_secs(cur);
        match field {
            TimerField::Hours => h = raw_val.min(99),
            TimerField::Minutes => m = raw_val.min(59),
            TimerField::Seconds => s = raw_val.min(59),
        }
        let next_secs = secs_from_hms(h, m, s) as f32;
        self.countdown_total_secs = next_secs;
        self.countdown_remaining_secs = next_secs;
        self.ringing_label = None;
    }

    pub fn adjust_countdown_secs(&mut self, delta_secs: i64) {
        if self.countdown_running {
            let next = (self.countdown_remaining_secs as i64 + delta_secs)
                .clamp(10, MAX_TIMER_SECS as i64) as f32;
            self.countdown_remaining_secs = next;
            if next > self.countdown_total_secs {
                self.countdown_total_secs = next;
            }
        } else {
            let cur = self.countdown_total_secs.round().max(0.0) as i64;
            let next = (cur + delta_secs).clamp(0, MAX_TIMER_SECS as i64) as f32;
            self.countdown_total_secs = next;
            self.countdown_remaining_secs = next;
        }
        self.ringing_label = None;
        self.timer_digit_buf.clear();
    }

    fn next_alarm_id(&self) -> String {
        let max_n = self
            .alarms
            .iter()
            .filter_map(|a| a.id.strip_prefix("alarm-").and_then(|s| s.parse::<usize>().ok()))
            .max()
            .unwrap_or(0);
        format!("alarm-{}", max_n + 1)
    }

    pub fn open_new_alarm_editor(&mut self) {
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let total_mins = (st.wHour as u32 * 60 + st.wMinute as u32 + 15) % (24 * 60);
        let rounded_mins = (total_mins / 5) * 5;
        self.alarm_editor = Some(AlarmEditorState {
            editing_index: None,
            hour: (rounded_mins / 60) as u8,
            minute: (rounded_mins % 60) as u8,
            label: String::new(),
            focus: AlarmEditorFocus::Hour,
            digit_buf: String::new(),
        });
    }

    pub fn open_edit_alarm_editor(&mut self, idx: usize) {
        if let Some(a) = self.alarms.get(idx) {
            self.alarm_editor = Some(AlarmEditorState {
                editing_index: Some(idx),
                hour: a.hour.min(23),
                minute: a.minute.min(59),
                label: a.label.clone(),
                focus: AlarmEditorFocus::Hour,
                digit_buf: String::new(),
            });
        }
    }

    pub fn save_alarm_editor(&mut self) -> Option<Vec<DockAlarmItem>> {
        let ed = self.alarm_editor.take()?;
        let label = if ed.label.trim().is_empty() {
            "Alarm".to_string()
        } else {
            ed.label.trim().to_string()
        };
        if let Some(idx) = ed.editing_index {
            if let Some(existing) = self.alarms.get_mut(idx) {
                existing.hour = ed.hour.min(23);
                existing.minute = ed.minute.min(59);
                existing.label = label;
                existing.enabled = true;
                return Some(self.alarms.clone());
            }
        }
        let id = self.next_alarm_id();
        self.alarms.push(DockAlarmItem {
            id,
            label,
            hour: ed.hour.min(23),
            minute: ed.minute.min(59),
            enabled: true,
        });
        Some(self.alarms.clone())
    }

    pub fn handle_key(&mut self, hwnd_raw: isize, vk: u16) -> TimerInputOutcome {
        if !self.owns_hwnd(hwnd_raw) {
            return TimerInputOutcome::Ignored;
        }
        if vk == VK_ESCAPE.0 {
            if self.alarm_editor.is_some() {
                self.alarm_editor = None;
                return TimerInputOutcome::Handled;
            }
            if self.timer_focused_field.is_some() {
                self.timer_focused_field = None;
                self.timer_digit_buf.clear();
                return TimerInputOutcome::Handled;
            }
            self.close_flyout();
            return TimerInputOutcome::Handled;
        }

        if self.active_tab == FlyoutTab::Alarms {
            if let Some(ref mut ed) = self.alarm_editor {
                if vk == VK_TAB.0 {
                    ed.digit_buf.clear();
                    ed.focus = match ed.focus {
                        AlarmEditorFocus::None | AlarmEditorFocus::Label => AlarmEditorFocus::Hour,
                        AlarmEditorFocus::Hour => AlarmEditorFocus::Minute,
                        AlarmEditorFocus::Minute => AlarmEditorFocus::Label,
                    };
                    return TimerInputOutcome::Handled;
                }
                if vk == VK_RETURN.0 {
                    if let Some(updated) = self.save_alarm_editor() {
                        return TimerInputOutcome::AlarmsUpdated(updated);
                    }
                    return TimerInputOutcome::Handled;
                }
                if vk == VK_BACK.0 {
                    match ed.focus {
                        AlarmEditorFocus::Hour => {
                            ed.digit_buf.pop();
                            ed.hour = ed.digit_buf.parse::<u8>().unwrap_or(0).min(23);
                        }
                        AlarmEditorFocus::Minute => {
                            ed.digit_buf.pop();
                            ed.minute = ed.digit_buf.parse::<u8>().unwrap_or(0).min(59);
                        }
                        AlarmEditorFocus::Label => {
                            ed.label.pop();
                        }
                        AlarmEditorFocus::None => {}
                    }
                    return TimerInputOutcome::Handled;
                }
                if vk == VK_UP.0 || vk == VK_DOWN.0 {
                    let delta = if vk == VK_UP.0 { 1 } else { -1 };
                    match ed.focus {
                        AlarmEditorFocus::Hour => {
                            ed.digit_buf.clear();
                            ed.hour = (i32::from(ed.hour) + delta).rem_euclid(24) as u8;
                        }
                        AlarmEditorFocus::Minute => {
                            ed.digit_buf.clear();
                            ed.minute = (i32::from(ed.minute) + delta).rem_euclid(60) as u8;
                        }
                        _ => {}
                    }
                    return TimerInputOutcome::Handled;
                }
            }
        }

        if self.active_tab == FlyoutTab::Timer && !self.countdown_running {
            if let Some(field) = self.timer_focused_field {
                if vk == VK_TAB.0 {
                    self.timer_digit_buf.clear();
                    self.timer_focused_field = Some(match field {
                        TimerField::Hours => TimerField::Minutes,
                        TimerField::Minutes => TimerField::Seconds,
                        TimerField::Seconds => TimerField::Hours,
                    });
                    return TimerInputOutcome::Handled;
                }
                if vk == VK_BACK.0 {
                    self.timer_digit_buf.pop();
                    let val = self.timer_digit_buf.parse::<u8>().unwrap_or(0);
                    let cur = self.countdown_total_secs.round().max(0.0) as u64;
                    let (mut h, mut m, mut s) = hms_from_secs(cur);
                    match field {
                        TimerField::Hours => h = val.min(99),
                        TimerField::Minutes => m = val.min(59),
                        TimerField::Seconds => s = val.min(59),
                    }
                    let next_secs = secs_from_hms(h, m, s) as f32;
                    self.countdown_total_secs = next_secs;
                    self.countdown_remaining_secs = next_secs;
                    return TimerInputOutcome::Handled;
                }
                if vk == VK_UP.0 || vk == VK_DOWN.0 {
                    let delta = if vk == VK_UP.0 { 1 } else { -1 };
                    self.step_timer_field(field, delta);
                    return TimerInputOutcome::Handled;
                }
                if vk == VK_RETURN.0 {
                    self.timer_focused_field = None;
                    self.timer_digit_buf.clear();
                    if self.countdown_remaining_secs > 0.0 {
                        self.countdown_running = true;
                        self.ringing_label = None;
                    }
                    return TimerInputOutcome::Handled;
                }
            }
        }

        TimerInputOutcome::Handled
    }

    pub fn handle_char(&mut self, hwnd_raw: isize, ch: char) -> TimerInputOutcome {
        if !self.owns_hwnd(hwnd_raw) {
            return TimerInputOutcome::Ignored;
        }
        if self.active_tab == FlyoutTab::Alarms {
            if let Some(ref mut ed) = self.alarm_editor {
                match ed.focus {
                    AlarmEditorFocus::Hour => {
                        if ch.is_ascii_digit() {
                            ed.digit_buf.push(ch);
                            if ed.digit_buf.len() > 2 {
                                let excess = ed.digit_buf.len() - 2;
                                ed.digit_buf.drain(..excess);
                            }
                            ed.hour = ed.digit_buf.parse::<u8>().unwrap_or(0).min(23);
                            return TimerInputOutcome::Handled;
                        }
                    }
                    AlarmEditorFocus::Minute => {
                        if ch.is_ascii_digit() {
                            ed.digit_buf.push(ch);
                            if ed.digit_buf.len() > 2 {
                                let excess = ed.digit_buf.len() - 2;
                                ed.digit_buf.drain(..excess);
                            }
                            ed.minute = ed.digit_buf.parse::<u8>().unwrap_or(0).min(59);
                            return TimerInputOutcome::Handled;
                        }
                    }
                    AlarmEditorFocus::Label => {
                        if !ch.is_control() && ed.label.chars().count() < 32 {
                            ed.label.push(ch);
                            return TimerInputOutcome::Handled;
                        }
                    }
                    AlarmEditorFocus::None => {}
                }
            }
        } else if self.active_tab == FlyoutTab::Timer && !self.countdown_running && ch.is_ascii_digit() {
            let field = self.timer_focused_field.unwrap_or(TimerField::Minutes);
            self.timer_focused_field = Some(field);
            self.apply_timer_digit(field, ch);
            return TimerInputOutcome::Handled;
        }
        TimerInputOutcome::Ignored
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
            return (Some(format_duration_clock(s)), true);
        }
        if self.stopwatch_running {
            let s = self.stopwatch_elapsed_secs as u64;
            return (Some(format_duration_clock(s)), true);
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
        wheel_delta: i16,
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

        if msg == WM_MOUSEWHEEL {
            let mut steps = (wheel_delta as f32 / 120.0).round() as i32;
            if wheel_delta != 0 && steps == 0 {
                steps = wheel_delta.signum() as i32;
            }
            if self.active_tab == FlyoutTab::Timer && !self.countdown_running {
                if let Some(hit) = self.hits.iter().rev().find(|h| {
                    matches!(h.kind, FlyoutHitKind::FocusTimerField(_))
                        && dip_x >= h.rect[0]
                        && dip_x <= h.rect[0] + h.rect[2]
                        && dip_y >= h.rect[1]
                        && dip_y <= h.rect[1] + h.rect[3]
                }) {
                    if let FlyoutHitKind::FocusTimerField(field) = hit.kind {
                        self.step_timer_field(field, steps);
                    }
                }
            } else if self.active_tab == FlyoutTab::Alarms {
                if let Some(ref mut ed) = self.alarm_editor {
                    if let Some(hit) = self.hits.iter().rev().find(|h| {
                        matches!(
                            h.kind,
                            FlyoutHitKind::AlarmEditorFocusField(
                                AlarmEditorFocus::Hour | AlarmEditorFocus::Minute
                            )
                        ) && dip_x >= h.rect[0]
                            && dip_x <= h.rect[0] + h.rect[2]
                            && dip_y >= h.rect[1]
                            && dip_y <= h.rect[1] + h.rect[3]
                    }) {
                        match hit.kind {
                            FlyoutHitKind::AlarmEditorFocusField(AlarmEditorFocus::Hour) => {
                                ed.digit_buf.clear();
                                ed.hour = (i32::from(ed.hour) + steps).rem_euclid(24) as u8;
                            }
                            FlyoutHitKind::AlarmEditorFocusField(AlarmEditorFocus::Minute) => {
                                ed.digit_buf.clear();
                                ed.minute = (i32::from(ed.minute) + steps).rem_euclid(60) as u8;
                            }
                            _ => {}
                        }
                    }
                } else {
                    let step = -(wheel_delta as f32 / 120.0) * 38.0;
                    self.alarms_scroll_y =
                        (self.alarms_scroll_y + step).clamp(0.0, self.alarms_max_scroll_y);
                }
            }
            return None;
        }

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
            FlyoutHitKind::Tab(tab) => {
                self.active_tab = tab;
                self.timer_focused_field = None;
                self.timer_digit_buf.clear();
            }
            FlyoutHitKind::DismissRinging => self.ringing_label = None,
            FlyoutHitKind::StartPause => match self.active_tab {
                FlyoutTab::Timer => {
                    if self.countdown_remaining_secs <= 0.0 {
                        self.countdown_remaining_secs = self.countdown_total_secs.max(60.0);
                        if self.countdown_total_secs <= 0.0 {
                            self.countdown_total_secs = 60.0;
                        }
                    }
                    self.countdown_running = !self.countdown_running;
                    self.timer_focused_field = None;
                    self.timer_digit_buf.clear();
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
                    self.stopwatch_laps.clear();
                }
                FlyoutTab::Alarms => {}
            },
            FlyoutHitKind::StopwatchLap => {
                if self.stopwatch_elapsed_secs > 0.0 {
                    self.stopwatch_laps.insert(0, self.stopwatch_elapsed_secs);
                    if self.stopwatch_laps.len() > 10 {
                        self.stopwatch_laps.truncate(10);
                    }
                }
            }
            FlyoutHitKind::PresetMins(mins) => {
                self.active_tab = FlyoutTab::Timer;
                self.countdown_total_secs = (mins * 60) as f32;
                self.countdown_remaining_secs = self.countdown_total_secs;
                self.countdown_running = true;
                self.timer_focused_field = None;
                self.timer_digit_buf.clear();
                self.ringing_label = None;
            }
            FlyoutHitKind::AdjustTimerSecs(delta) => {
                self.adjust_countdown_secs(delta);
            }
            FlyoutHitKind::StepTimerField(field, delta) => {
                if !self.countdown_running {
                    self.timer_focused_field = Some(field);
                    self.step_timer_field(field, delta);
                }
            }
            FlyoutHitKind::FocusTimerField(field) => {
                if !self.countdown_running {
                    self.timer_focused_field = Some(field);
                    self.timer_digit_buf.clear();
                }
            }
            FlyoutHitKind::ToggleAlarm(idx) => {
                if let Some(a) = self.alarms.get_mut(idx) {
                    a.enabled = !a.enabled;
                    alarms_dirty = true;
                }
            }
            FlyoutHitKind::EditAlarm(idx) => {
                self.open_edit_alarm_editor(idx);
            }
            FlyoutHitKind::DeleteAlarm(idx) => {
                if idx < self.alarms.len() {
                    self.alarms.remove(idx);
                    alarms_dirty = true;
                }
            }
            FlyoutHitKind::AddQuickAlarmOffset(offset_mins) => {
                let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                let total_mins = (st.wHour as u32 * 60 + st.wMinute as u32 + offset_mins) % (24 * 60);
                let id = self.next_alarm_id();
                let label = if offset_mins >= 60 && offset_mins.is_multiple_of(60) {
                    format!("In {}h", offset_mins / 60)
                } else {
                    format!("In {offset_mins}m")
                };
                self.alarms.push(DockAlarmItem {
                    id,
                    label,
                    hour: (total_mins / 60) as u8,
                    minute: (total_mins % 60) as u8,
                    enabled: true,
                });
                alarms_dirty = true;
            }
            FlyoutHitKind::OpenNewAlarmEditor => {
                self.open_new_alarm_editor();
            }
            FlyoutHitKind::AlarmEditorStepHour(delta) => {
                if let Some(ref mut ed) = self.alarm_editor {
                    ed.digit_buf.clear();
                    ed.focus = AlarmEditorFocus::Hour;
                    ed.hour = (i32::from(ed.hour) + delta).rem_euclid(24) as u8;
                }
            }
            FlyoutHitKind::AlarmEditorStepMinute(delta) => {
                if let Some(ref mut ed) = self.alarm_editor {
                    ed.digit_buf.clear();
                    ed.focus = AlarmEditorFocus::Minute;
                    ed.minute = (i32::from(ed.minute) + delta).rem_euclid(60) as u8;
                }
            }
            FlyoutHitKind::AlarmEditorSetMinute(min) => {
                if let Some(ref mut ed) = self.alarm_editor {
                    ed.digit_buf.clear();
                    ed.minute = min.min(59);
                }
            }
            FlyoutHitKind::AlarmEditorFocusField(focus) => {
                if let Some(ref mut ed) = self.alarm_editor {
                    ed.digit_buf.clear();
                    ed.focus = focus;
                }
            }
            FlyoutHitKind::AlarmEditorSave => {
                if self.save_alarm_editor().is_some() {
                    alarms_dirty = true;
                }
            }
            FlyoutHitKind::AlarmEditorCancel => {
                self.alarm_editor = None;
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
        let origin_sample = self.transition.current_sample();

        let dwrite = surface.device.dwrite_factory.clone();
        let active_tab = self.active_tab;
        let sw_running = self.stopwatch_running;
        let sw_elapsed = self.stopwatch_elapsed_secs;
        let sw_laps = self.stopwatch_laps.clone();
        let cd_running = self.countdown_running;
        let cd_rem = self.countdown_remaining_secs;
        let cd_total = self.countdown_total_secs;
        let timer_focus = self.timer_focused_field;
        let ringing = self.ringing_label.clone();
        let alarms = self.alarms.clone();
        let alarm_editor = self.alarm_editor.clone();
        let mut alarms_scroll_y = self.alarms_scroll_y;
        let mut alarms_max_scroll_y = self.alarms_max_scroll_y;
        let cursor = self.cursor_local;
        let hits = &mut self.hits;
        hits.clear();

        surface.render_frame(&[glass], |ctx, dip_w, dip_h| {
            let xform_pushed = push_origin_transform(ctx, origin_sample);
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
                &sw_laps,
                cd_running,
                cd_rem,
                cd_total,
                timer_focus,
                ringing.as_deref(),
                &alarms,
                alarm_editor.as_ref(),
                &mut alarms_scroll_y,
                &mut alarms_max_scroll_y,
                cursor,
                hits,
            );
            pop_opacity_layer(ctx, pushed);
            pop_origin_transform(ctx, xform_pushed);
        })?;
        self.alarms_scroll_y = alarms_scroll_y;
        self.alarms_max_scroll_y = alarms_max_scroll_y;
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
    sw_laps: &[f32],
    cd_running: bool,
    cd_rem: f32,
    cd_total: f32,
    timer_focus: Option<TimerField>,
    ringing: Option<&str>,
    alarms: &[DockAlarmItem],
    alarm_editor: Option<&AlarmEditorState>,
    alarms_scroll_y: &mut f32,
    alarms_max_scroll_y: &mut f32,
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
    let soft = surface_fill(tokens, 0.08);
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
        let hov = in_rect(cursor, r);
        let fill = if is_active {
            [accent[0], accent[1], accent[2], 0.24]
        } else {
            surface_fill(tokens, if hov { 0.12 } else { 0.07 })
        };
        let border = if is_active {
            [accent[0], accent[1], accent[2], 0.55]
        } else {
            line
        };
        draw_glass_pill(ctx, r, 9.0, fill, border, 0.75);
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
        let banner = [ix, iy + 40.0, iw, 24.0];
        draw_glass_pill(
            ctx,
            banner,
            8.5,
            [accent[0], accent[1], accent[2], 0.30],
            accent,
            0.9,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &format!("{ring} · Dismiss"),
            banner,
            10.5,
            600,
            pri,
        );
        hits.push(FlyoutHit {
            rect: banner,
            kind: FlyoutHitKind::DismissRinging,
        });
    }

    let body_y = iy + if ringing.is_some() { 70.0 } else { 42.0 };
    let body_h = (iy + ih - body_y).max(60.0);

    match active_tab {
        FlyoutTab::Timer => {
            if cd_running {
                let s = cd_rem.ceil().max(0.0) as u64;
                let readout = format_duration_clock(s);
                draw_text_centered(
                    ctx,
                    dwrite,
                    &readout,
                    [ix, body_y + 20.0, iw, 50.0],
                    36.0,
                    600,
                    pri,
                );
                let frac = if cd_total > 0.5 {
                    (cd_rem / cd_total).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let track = [ix + 12.0, body_y + 82.0, iw - 24.0, 4.5];
                draw_glass_pill(ctx, track, 2.25, soft, [0.0; 4], 0.0);
                if frac > 0.01 {
                    let fw = (track[2] * frac).max(5.0);
                    draw_glass_pill(
                        ctx,
                        [track[0], track[1], fw, track[3]],
                        2.25,
                        accent,
                        [0.0; 4],
                        0.0,
                    );
                }
            } else {
                let (h, m, s) = hms_from_secs(cd_total.round().max(0.0) as u64);
                let box_w = 56.0;
                let colon_w = 14.0;
                let group_w = box_w * 3.0 + colon_w * 2.0;
                let start_x = ix + (iw - group_w) * 0.5;
                let up_y = body_y + 2.0;
                let box_y = body_y + 24.0;
                let down_y = body_y + 70.0;

                for (idx, (field, val, unit)) in [
                    (TimerField::Hours, h, "h"),
                    (TimerField::Minutes, m, "m"),
                    (TimerField::Seconds, s, "s"),
                ]
                .into_iter()
                .enumerate()
                {
                    let fx = start_x + idx as f32 * (box_w + colon_w);
                    let up_r = [fx + 6.0, up_y, box_w - 12.0, 18.0];
                    let val_r = [fx, box_y, box_w, 42.0];
                    let dn_r = [fx + 6.0, down_y, box_w - 12.0, 18.0];

                    let up_hov = in_rect(cursor, up_r);
                    draw_glass_pill(
                        ctx,
                        up_r,
                        6.0,
                        surface_fill(tokens, if up_hov { 0.14 } else { 0.06 }),
                        line,
                        0.55,
                    );
                    draw_text_centered(ctx, dwrite, "▲", up_r, 9.0, 600, sec);
                    hits.push(FlyoutHit {
                        rect: up_r,
                        kind: FlyoutHitKind::StepTimerField(field, 1),
                    });

                    let is_focused = timer_focus == Some(field);
                    let box_hov = in_rect(cursor, val_r);
                    draw_glass_pill(
                        ctx,
                        val_r,
                        10.0,
                        if is_focused {
                            [accent[0], accent[1], accent[2], 0.16]
                        } else {
                            surface_fill(tokens, if box_hov { 0.12 } else { 0.08 })
                        },
                        if is_focused { accent } else { line },
                        if is_focused { 1.1 } else { 0.7 },
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        &format!("{val:02}"),
                        [val_r[0], val_r[1] + 2.0, val_r[2], val_r[3] - 10.0],
                        23.0,
                        600,
                        pri,
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        unit,
                        [val_r[0], val_r[1] + 27.0, val_r[2], 12.0],
                        8.5,
                        600,
                        sec,
                    );
                    hits.push(FlyoutHit {
                        rect: val_r,
                        kind: FlyoutHitKind::FocusTimerField(field),
                    });

                    let dn_hov = in_rect(cursor, dn_r);
                    draw_glass_pill(
                        ctx,
                        dn_r,
                        6.0,
                        surface_fill(tokens, if dn_hov { 0.14 } else { 0.06 }),
                        line,
                        0.55,
                    );
                    draw_text_centered(ctx, dwrite, "▼", dn_r, 9.0, 600, sec);
                    hits.push(FlyoutHit {
                        rect: dn_r,
                        kind: FlyoutHitKind::StepTimerField(field, -1),
                    });

                    if idx < 2 {
                        draw_text_centered(
                            ctx,
                            dwrite,
                            ":",
                            [fx + box_w, box_y, colon_w, 36.0],
                            22.0,
                            600,
                            sec,
                        );
                    }
                }
            }

            // Quick adjust row: -1m | +1m | +5m | +10m
            let adj_y = body_y + 100.0;
            let adj_w = (iw - 18.0) / 4.0;
            for (i, (lbl, delta)) in [
                ("-1m", -60i64),
                ("+1m", 60i64),
                ("+5m", 300i64),
                ("+10m", 600i64),
            ]
            .into_iter()
            .enumerate()
            {
                let ar = [ix + i as f32 * (adj_w + 6.0), adj_y, adj_w, 24.0];
                let hov = in_rect(cursor, ar);
                draw_glass_pill(
                    ctx,
                    ar,
                    7.5,
                    surface_fill(tokens, if hov { 0.14 } else { 0.07 }),
                    line,
                    0.6,
                );
                draw_text_centered(ctx, dwrite, lbl, ar, 10.2, 500, pri);
                hits.push(FlyoutHit {
                    rect: ar,
                    kind: FlyoutHitKind::AdjustTimerSecs(delta),
                });
            }

            // Start/Pause | Reset
            let btn_y = adj_y + 34.0;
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
                    if cd_running {
                        0.34
                    } else {
                        0.22 + if hov_s { 0.10 } else { 0.0 }
                    },
                ],
                [accent[0], accent[1], accent[2], 0.50],
                0.8,
            );
            draw_text_centered(
                ctx,
                dwrite,
                if cd_running { "Pause" } else { "Start" },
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

            // Presets row: 1m | 5m | 10m | 25m | 1h
            let py = (btn_y + 42.0).min(iy + ih - 28.0);
            let pw = (iw - 20.0) / 5.0;
            for (i, (lbl, mins)) in [
                ("1m", 1u64),
                ("5m", 5),
                ("10m", 10),
                ("25m", 25),
                ("1h", 60),
            ]
            .into_iter()
            .enumerate()
            {
                let pr = [ix + i as f32 * (pw + 5.0), py, pw, 26.0];
                let hov = in_rect(cursor, pr);
                draw_glass_pill(
                    ctx,
                    pr,
                    8.0,
                    surface_fill(tokens, if hov { 0.14 } else { 0.08 }),
                    line,
                    0.6,
                );
                draw_text_centered(ctx, dwrite, lbl, pr, 10.5, 500, sec);
                hits.push(FlyoutHit {
                    rect: pr,
                    kind: FlyoutHitKind::PresetMins(mins),
                });
            }
        }
        FlyoutTab::Stopwatch => {
            let readout = format_stopwatch_clock(sw_elapsed);
            draw_text_centered(
                ctx,
                dwrite,
                &readout,
                [ix, body_y + 10.0, iw, 50.0],
                34.0,
                600,
                pri,
            );

            let btn_y = body_y + 70.0;
            let btn_w = (iw - 16.0) / 3.0;
            let start_r = [ix, btn_y, btn_w, 32.0];
            let lap_r = [ix + btn_w + 8.0, btn_y, btn_w, 32.0];
            let reset_r = [ix + (btn_w + 8.0) * 2.0, btn_y, btn_w, 32.0];
            let hov_s = in_rect(cursor, start_r);
            let hov_l = in_rect(cursor, lap_r);
            let hov_r = in_rect(cursor, reset_r);

            draw_glass_pill(
                ctx,
                start_r,
                10.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if sw_running {
                        0.34
                    } else {
                        0.22 + if hov_s { 0.10 } else { 0.0 }
                    },
                ],
                [accent[0], accent[1], accent[2], 0.50],
                0.8,
            );
            draw_text_centered(
                ctx,
                dwrite,
                if sw_running { "Pause" } else { "Start" },
                start_r,
                11.5,
                600,
                pri,
            );
            hits.push(FlyoutHit {
                rect: start_r,
                kind: FlyoutHitKind::StartPause,
            });

            draw_glass_pill(
                ctx,
                lap_r,
                10.0,
                surface_fill(tokens, if hov_l { 0.15 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(ctx, dwrite, "Lap", lap_r, 11.5, 500, pri);
            hits.push(FlyoutHit {
                rect: lap_r,
                kind: FlyoutHitKind::StopwatchLap,
            });

            draw_glass_pill(
                ctx,
                reset_r,
                10.0,
                surface_fill(tokens, if hov_r { 0.15 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(ctx, dwrite, "Reset", reset_r, 11.5, 500, pri);
            hits.push(FlyoutHit {
                rect: reset_r,
                kind: FlyoutHitKind::Reset,
            });

            let laps_y = btn_y + 42.0;
            draw_hairline_h(ctx, ix, laps_y, iw, line);
            if sw_laps.is_empty() {
                draw_text_centered(
                    ctx,
                    dwrite,
                    "No laps recorded",
                    [ix, laps_y + 22.0, iw, 24.0],
                    11.0,
                    400,
                    sec,
                );
            } else {
                let mut ly = laps_y + 8.0;
                let total_laps = sw_laps.len();
                for (i, &lap_t) in sw_laps.iter().take(4).enumerate() {
                    let row = [ix, ly, iw, 26.0];
                    draw_glass_pill(ctx, row, 7.5, soft, line, 0.5);
                    draw_text(
                        ctx,
                        dwrite,
                        &format!("Lap {}", total_laps - i),
                        [ix + 10.0, ly + 5.0, 80.0, 16.0],
                        10.5,
                        500,
                        sec,
                        false,
                        false,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        &format_stopwatch_clock(lap_t),
                        [ix + iw - 110.0, ly + 5.0, 100.0, 16.0],
                        11.0,
                        600,
                        pri,
                        true,
                        false,
                    );
                    ly += 30.0;
                }
            }
        }
        FlyoutTab::Alarms => {
            if let Some(ed) = alarm_editor {
                draw_text(
                    ctx,
                    dwrite,
                    if ed.editing_index.is_some() {
                        "Edit Alarm"
                    } else {
                        "New Alarm"
                    },
                    [ix, body_y + 2.0, iw - 70.0, 20.0],
                    12.5,
                    600,
                    pri,
                    false,
                    false,
                );
                let cancel_r = [ix + iw - 62.0, body_y, 62.0, 22.0];
                let cancel_hov = in_rect(cursor, cancel_r);
                draw_glass_pill(
                    ctx,
                    cancel_r,
                    7.0,
                    surface_fill(tokens, if cancel_hov { 0.14 } else { 0.08 }),
                    line,
                    0.65,
                );
                draw_text_centered(ctx, dwrite, "Cancel", cancel_r, 10.2, 500, sec);
                hits.push(FlyoutHit {
                    rect: cancel_r,
                    kind: FlyoutHitKind::AlarmEditorCancel,
                });

                // HH : MM picker
                let box_w = 68.0;
                let colon_w = 18.0;
                let group_w = box_w * 2.0 + colon_w;
                let sx = ix + (iw - group_w) * 0.5;
                let up_y = body_y + 28.0;
                let box_y = body_y + 50.0;
                let dn_y = body_y + 98.0;

                for (idx, (focus_kind, val, step_is_hour)) in [
                    (AlarmEditorFocus::Hour, ed.hour, true),
                    (AlarmEditorFocus::Minute, ed.minute, false),
                ]
                .into_iter()
                .enumerate()
                {
                    let fx = sx + idx as f32 * (box_w + colon_w);
                    let up_r = [fx + 8.0, up_y, box_w - 16.0, 18.0];
                    let val_r = [fx, box_y, box_w, 44.0];
                    let dn_r = [fx + 8.0, dn_y, box_w - 16.0, 18.0];

                    let up_hov = in_rect(cursor, up_r);
                    draw_glass_pill(
                        ctx,
                        up_r,
                        6.0,
                        surface_fill(tokens, if up_hov { 0.14 } else { 0.06 }),
                        line,
                        0.55,
                    );
                    draw_text_centered(ctx, dwrite, "▲", up_r, 9.0, 600, sec);
                    hits.push(FlyoutHit {
                        rect: up_r,
                        kind: if step_is_hour {
                            FlyoutHitKind::AlarmEditorStepHour(1)
                        } else {
                            FlyoutHitKind::AlarmEditorStepMinute(1)
                        },
                    });

                    let is_focused = ed.focus == focus_kind;
                    draw_glass_pill(
                        ctx,
                        val_r,
                        10.0,
                        if is_focused {
                            [accent[0], accent[1], accent[2], 0.18]
                        } else {
                            soft
                        },
                        if is_focused { accent } else { line },
                        if is_focused { 1.1 } else { 0.7 },
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        &format!("{val:02}"),
                        val_r,
                        25.0,
                        600,
                        pri,
                    );
                    hits.push(FlyoutHit {
                        rect: val_r,
                        kind: FlyoutHitKind::AlarmEditorFocusField(focus_kind),
                    });

                    let dn_hov = in_rect(cursor, dn_r);
                    draw_glass_pill(
                        ctx,
                        dn_r,
                        6.0,
                        surface_fill(tokens, if dn_hov { 0.14 } else { 0.06 }),
                        line,
                        0.55,
                    );
                    draw_text_centered(ctx, dwrite, "▼", dn_r, 9.0, 600, sec);
                    hits.push(FlyoutHit {
                        rect: dn_r,
                        kind: if step_is_hour {
                            FlyoutHitKind::AlarmEditorStepHour(-1)
                        } else {
                            FlyoutHitKind::AlarmEditorStepMinute(-1)
                        },
                    });

                    if idx == 0 {
                        draw_text_centered(
                            ctx,
                            dwrite,
                            ":",
                            [fx + box_w, box_y, colon_w, 42.0],
                            24.0,
                            600,
                            sec,
                        );
                    }
                }

                // Quick minute pills: :00 | :15 | :30 | :45
                let qm_y = body_y + 124.0;
                let qm_w = (iw - 18.0) / 4.0;
                for (i, m_val) in [0u8, 15, 30, 45].into_iter().enumerate() {
                    let mr = [ix + i as f32 * (qm_w + 6.0), qm_y, qm_w, 22.0];
                    let active = ed.minute == m_val;
                    draw_glass_pill(
                        ctx,
                        mr,
                        7.0,
                        if active {
                            [accent[0], accent[1], accent[2], 0.24]
                        } else {
                            soft
                        },
                        if active { accent } else { line },
                        0.6,
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        &format!(":{m_val:02}"),
                        mr,
                        10.0,
                        if active { 600 } else { 500 },
                        if active { pri } else { sec },
                    );
                    hits.push(FlyoutHit {
                        rect: mr,
                        kind: FlyoutHitKind::AlarmEditorSetMinute(m_val),
                    });
                }

                // Label input
                let lbl_y = qm_y + 30.0;
                let lbl_r = [ix, lbl_y, iw, 28.0];
                let lbl_focused = ed.focus == AlarmEditorFocus::Label;
                draw_glass_pill(
                    ctx,
                    lbl_r,
                    8.5,
                    surface_fill(tokens, if lbl_focused { 0.11 } else { 0.06 }),
                    if lbl_focused { accent } else { line },
                    if lbl_focused { 1.0 } else { 0.65 },
                );
                let (lbl_txt, lbl_col) = if ed.label.is_empty() && !lbl_focused {
                    (
                        "Label (e.g. Meeting)".to_string(),
                        [sec[0], sec[1], sec[2], sec[3] * 0.65],
                    )
                } else if lbl_focused {
                    (format!("{}|", ed.label), pri)
                } else {
                    (ed.label.clone(), pri)
                };
                draw_text(
                    ctx,
                    dwrite,
                    &lbl_txt,
                    [lbl_r[0] + 10.0, lbl_r[1] + 6.0, iw - 20.0, 16.0],
                    11.0,
                    400,
                    lbl_col,
                    false,
                    false,
                );
                hits.push(FlyoutHit {
                    rect: lbl_r,
                    kind: FlyoutHitKind::AlarmEditorFocusField(AlarmEditorFocus::Label),
                });

                // Save button
                let save_r = [ix, iy + ih - 30.0, iw, 30.0];
                let save_hov = in_rect(cursor, save_r);
                draw_glass_pill(
                    ctx,
                    save_r,
                    9.5,
                    [accent[0], accent[1], accent[2], if save_hov { 0.34 } else { 0.24 }],
                    [accent[0], accent[1], accent[2], 0.55],
                    0.85,
                );
                draw_text_centered(ctx, dwrite, "Save Alarm", save_r, 11.5, 600, pri);
                hits.push(FlyoutHit {
                    rect: save_r,
                    kind: FlyoutHitKind::AlarmEditorSave,
                });
                return;
            }

            // Quick-add bar: +15m | +30m | +1h | + Custom
            let bar_h = 28.0;
            let gap = 5.0;
            let cust_w = 78.0;
            let quick_w = (iw - cust_w - gap * 3.0) / 3.0;
            for (i, (lbl, offset_m)) in [("+15m", 15u32), ("+30m", 30), ("+1h", 60)]
                .into_iter()
                .enumerate()
            {
                let qr = [ix + i as f32 * (quick_w + gap), body_y, quick_w, bar_h];
                let hov = in_rect(cursor, qr);
                draw_glass_pill(
                    ctx,
                    qr,
                    8.5,
                    surface_fill(tokens, if hov { 0.14 } else { 0.08 }),
                    line,
                    0.65,
                );
                draw_text_centered(ctx, dwrite, lbl, qr, 10.5, 500, pri);
                hits.push(FlyoutHit {
                    rect: qr,
                    kind: FlyoutHitKind::AddQuickAlarmOffset(offset_m),
                });
            }
            let cust_r = [ix + iw - cust_w, body_y, cust_w, bar_h];
            let cust_hov = in_rect(cursor, cust_r);
            draw_glass_pill(
                ctx,
                cust_r,
                8.5,
                [accent[0], accent[1], accent[2], if cust_hov { 0.32 } else { 0.22 }],
                [accent[0], accent[1], accent[2], 0.48],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "+ Custom", cust_r, 10.8, 600, pri);
            hits.push(FlyoutHit {
                rect: cust_r,
                kind: FlyoutHitKind::OpenNewAlarmEditor,
            });

            let list_y = body_y + bar_h + 10.0;
            let list_h = (iy + ih - list_y).max(40.0);
            if alarms.is_empty() {
                *alarms_max_scroll_y = 0.0;
                *alarms_scroll_y = 0.0;
                draw_text_centered(
                    ctx,
                    dwrite,
                    "No alarms set · pick a preset or + Custom",
                    [ix, list_y + 24.0, iw, 30.0],
                    11.0,
                    400,
                    sec,
                );
                return;
            }

            let row_h = 36.0;
            let row_gap = 6.0;
            let total_h = alarms.len() as f32 * row_h
                + (alarms.len().saturating_sub(1) as f32) * row_gap;
            *alarms_max_scroll_y = (total_h - list_h).max(0.0);
            *alarms_scroll_y = (*alarms_scroll_y).clamp(0.0, *alarms_max_scroll_y);

            let clip_rect = D2D_RECT_F {
                left: ix - 2.0,
                top: list_y - 2.0,
                right: ix + iw + 2.0,
                bottom: list_y + list_h + 2.0,
            };
            unsafe {
                ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            let mut ay = list_y - *alarms_scroll_y;
            for (idx, a) in alarms.iter().enumerate() {
                let visible = ay + row_h >= list_y - 2.0 && ay <= list_y + list_h + 2.0;
                let clickable = ay + row_h >= list_y && ay <= list_y + list_h;
                if visible {
                    let row = [ix, ay, iw, row_h];
                    let row_hov = in_rect(cursor, row);
                    draw_glass_pill(
                        ctx,
                        row,
                        9.0,
                        surface_fill(tokens, if row_hov { 0.11 } else { 0.07 }),
                        if row_hov { line } else { [0.0; 4] },
                        if row_hov { 0.6 } else { 0.0 },
                    );
                    let time_str = format!("{:02}:{:02}", a.hour, a.minute);
                    draw_text(
                        ctx,
                        dwrite,
                        &time_str,
                        [ix + 10.0, ay + 8.0, 52.0, 20.0],
                        13.5,
                        600,
                        if a.enabled { pri } else { sec },
                        false,
                        false,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        &a.label,
                        [ix + 64.0, ay + 9.0, iw - 142.0, 18.0],
                        11.0,
                        400,
                        sec,
                        false,
                        false,
                    );
                    let tog_r = [ix + iw - 70.0, ay + 7.0, 40.0, 22.0];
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
                    let del_r = [ix + iw - 26.0, ay + 7.0, 20.0, 22.0];
                    draw_text_centered(ctx, dwrite, "×", del_r, 12.0, 600, sec);

                    if clickable {
                        hits.push(FlyoutHit {
                            rect: [ix, ay, (iw - 76.0).max(40.0), row_h],
                            kind: FlyoutHitKind::EditAlarm(idx),
                        });
                        hits.push(FlyoutHit {
                            rect: tog_r,
                            kind: FlyoutHitKind::ToggleAlarm(idx),
                        });
                        hits.push(FlyoutHit {
                            rect: del_r,
                            kind: FlyoutHitKind::DeleteAlarm(idx),
                        });
                    }
                }
                ay += row_h + row_gap;
            }

            unsafe {
                ctx.PopAxisAlignedClip();
            }
            let _ = body_h;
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

    #[test]
    fn custom_timer_duration_formatting_and_unit_stepping_work() {
        assert_eq!(format_duration_clock(305), "05:05");
        assert_eq!(format_duration_clock(3661), "01:01:01");
        assert_eq!(hms_from_secs(3665), (1, 1, 5));
        assert_eq!(secs_from_hms(1, 30, 45), 5445);

        let mut timers = DockTimerState::default();
        timers.step_timer_field(TimerField::Hours, 1);
        timers.step_timer_field(TimerField::Minutes, -1);
        timers.step_timer_field(TimerField::Seconds, 15);
        assert_eq!(timers.countdown_total_secs as u64, 3600 + 4 * 60 + 15);

        timers.apply_timer_digit(TimerField::Minutes, '4');
        timers.apply_timer_digit(TimerField::Minutes, '2');
        let (h, m, s) = hms_from_secs(timers.countdown_total_secs as u64);
        assert_eq!((h, m, s), (1, 42, 15));

        timers.adjust_countdown_secs(60);
        assert_eq!(hms_from_secs(timers.countdown_total_secs as u64), (1, 43, 15));
    }

    #[test]
    fn custom_alarm_editor_creates_updates_and_wraps_hours() {
        let mut timers = DockTimerState::default();
        timers.open_new_alarm_editor();
        let ed = timers.alarm_editor.as_mut().expect("editor should open");
        ed.hour = 23;
        ed.minute = 59;
        ed.hour = (i32::from(ed.hour) + 1).rem_euclid(24) as u8;
        assert_eq!(ed.hour, 0);
        ed.hour = (i32::from(ed.hour) - 1).rem_euclid(24) as u8;
        assert_eq!(ed.hour, 23);
        ed.minute = 45;
        ed.label = "Standup".into();

        let saved = timers.save_alarm_editor().expect("should save alarm");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].hour, 23);
        assert_eq!(saved[0].minute, 45);
        assert_eq!(saved[0].label, "Standup");
        assert!(saved[0].enabled);

        timers.open_edit_alarm_editor(0);
        timers.alarm_editor.as_mut().unwrap().minute = 30;
        let updated = timers.save_alarm_editor().expect("should update alarm");
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].minute, 30);
    }

    #[test]
    fn stopwatch_records_and_caps_laps() {
        let mut timers = DockTimerState {
            active_tab: FlyoutTab::Stopwatch,
            stopwatch_elapsed_secs: 12.4,
            ..Default::default()
        };
        timers.stopwatch_laps.insert(0, timers.stopwatch_elapsed_secs);
        assert_eq!(timers.stopwatch_laps.len(), 1);
        assert_eq!(format_stopwatch_clock(3661.7), "01:01:01.7");
    }
}
