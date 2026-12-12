use miniglass_core::{ThemeId, WidgetKind};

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
pub(crate) enum TodoTab {
    Tasks,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TodoInputFocus {
    None,
    NewTaskText,
    NewTaskDeadline,
    EditTaskText(usize),
    EditTaskDeadline(usize),
    QuickNote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeadlineUrgency {
    Overdue,
    Today,
    Soon,
    Normal,
}

#[derive(Debug, Clone)]
pub(crate) enum WidgetHitAction {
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
pub(crate) struct WidgetHit {
    pub(crate) rect: [f32; 4],
    pub(crate) action: WidgetHitAction,
}

#[derive(Debug, Clone)]
pub(crate) struct CalcState {
    pub(crate) display: String,
    pub(crate) acc: Option<f64>,
    pub(crate) pending_op: Option<char>,
    pub(crate) clear_next: bool,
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
    pub(crate) fn press(&mut self, btn: &str) {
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
        if let (Some(a), Some(op), Ok(b)) =
            (self.acc, self.pending_op, self.display.parse::<f64>())
        {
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
pub(crate) struct TimerState {
    pub(crate) total_secs: f32,
    pub(crate) remaining_secs: f32,
    pub(crate) running: bool,
    pub(crate) is_stopwatch: bool,
    pub(crate) elapsed_secs: f32,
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

pub(crate) struct TodoRenderState<'a> {
    pub(crate) tab: TodoTab,
    pub(crate) focus: TodoInputFocus,
    pub(crate) draft_text: &'a str,
    pub(crate) draft_deadline: Option<&'a str>,
    pub(crate) custom_deadline_buf: &'a str,
    pub(crate) edit_text: &'a str,
    pub(crate) edit_deadline: Option<&'a str>,
    pub(crate) edit_deadline_buf: &'a str,
    pub(crate) scroll_y: &'a mut f32,
    pub(crate) max_scroll_y: &'a mut f32,
    pub(crate) cursor: Option<[f32; 2]>,
}

pub(crate) fn adjust_widget_timer_secs(timer: &mut TimerState, delta_secs: i64) {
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

pub(crate) fn format_mm_ss(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

pub(crate) fn format_calc_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.4}", v)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

pub(crate) fn weekday_name(dow: u16) -> &'static str {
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

pub(crate) fn month_short_name(m: u16) -> &'static str {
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

pub(crate) fn days_in_month(year: i32, month: u32) -> u32 {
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

pub(crate) fn next_todo_id(todos: &[miniglass_core::config::TodoItem]) -> String {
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

pub(crate) fn resolve_deadline_value(preset: Option<&str>, custom_buf: &str) -> Option<String> {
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

pub(crate) fn local_date_ymd() -> (i32, u32, u32) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (i32::from(st.wYear), u32::from(st.wMonth), u32::from(st.wDay))
}

pub(crate) fn format_iso_date(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

pub(crate) fn add_days_ymd(
    mut year: i32,
    mut month: u32,
    mut day: u32,
    delta_days: i32,
) -> (i32, u32, u32) {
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

pub(crate) fn classify_deadline(raw: &str, today: (i32, u32, u32)) -> (String, DeadlineUrgency) {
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
pub(crate) fn weekday_mon0(mut y: i32, m: i32, d: i32) -> usize {
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    let sun0 = (y + y / 4 - y / 100 + y / 400 + t[(m - 1).clamp(0, 11) as usize] + d) % 7;
    ((sun0 + 6) % 7) as usize
}
