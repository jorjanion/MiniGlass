use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

use miniglass_core::WorldClockEntry;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

pub(super) struct WorldCityPreset {
    pub(super) id: &'static str,
    pub(super) city: &'static str,
    pub(super) utc_offset_minutes: i32,
}

const WORLD_CITY_PRESETS: &[WorldCityPreset] = &[
    WorldCityPreset { id: "utc", city: "UTC", utc_offset_minutes: 0 },
    WorldCityPreset { id: "london", city: "London", utc_offset_minutes: 0 },
    WorldCityPreset { id: "madrid", city: "Madrid", utc_offset_minutes: 60 },
    WorldCityPreset { id: "paris", city: "Paris", utc_offset_minutes: 60 },
    WorldCityPreset { id: "berlin", city: "Berlin", utc_offset_minutes: 60 },
    WorldCityPreset { id: "dubai", city: "Dubai", utc_offset_minutes: 240 },
    WorldCityPreset { id: "tokyo", city: "Tokyo", utc_offset_minutes: 540 },
    WorldCityPreset { id: "seoul", city: "Seoul", utc_offset_minutes: 540 },
    WorldCityPreset { id: "singapore", city: "Singapore", utc_offset_minutes: 480 },
    WorldCityPreset { id: "sydney", city: "Sydney", utc_offset_minutes: 660 },
    WorldCityPreset { id: "ny", city: "New York", utc_offset_minutes: -300 },
    WorldCityPreset { id: "la", city: "Los Angeles", utc_offset_minutes: -480 },
    WorldCityPreset { id: "cdmx", city: "Mexico City", utc_offset_minutes: -360 },
    WorldCityPreset { id: "sao", city: "Sao Paulo", utc_offset_minutes: -180 },
];

pub(super) fn available_world_presets(existing: &[WorldClockEntry]) -> Vec<&'static WorldCityPreset> {
    WORLD_CITY_PRESETS
        .iter()
        .filter(|p| !existing.iter().any(|e| e.id == p.id || e.city.eq_ignore_ascii_case(p.city)))
        .collect()
}

pub(crate) fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub(crate) fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Returns Monday-first day index (`0 = Mon` .. `6 = Sun`).
pub(crate) fn weekday_monday_first(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut yy = y;
    let mm = m.clamp(1, 12) as usize;
    if mm < 3 {
        yy -= 1;
    }
    let sun_zero = (yy + yy / 4 - yy / 100 + yy / 400 + T[mm - 1] + d as i32).rem_euclid(7) as u32;
    (sun_zero + 6) % 7
}

pub(crate) fn calendar_month_cells(y: i32, m: u32) -> [Option<u32>; 42] {
    let mut cells = [None; 42];
    let first = weekday_monday_first(y, m, 1) as usize;
    let total = days_in_month(y, m);
    for day in 1..=total {
        let slot = first + (day as usize - 1);
        if slot < 42 {
            cells[slot] = Some(day);
        }
    }
    cells
}

pub(crate) fn format_world_clock_time(
    utc_h: u16,
    utc_m: u16,
    utc_s: u16,
    offset_minutes: i32,
    use_24h: bool,
) -> (String, &'static str) {
    let total =
        i32::from(utc_h) * 3600 + i32::from(utc_m) * 60 + i32::from(utc_s) + offset_minutes * 60;
    let day_tag = if total < 0 {
        "Yesterday"
    } else if total >= 86_400 {
        "Tomorrow"
    } else {
        "Today"
    };
    let rem = total.rem_euclid(86_400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let txt = if use_24h {
        format!("{:02}:{:02}", hh, mm)
    } else {
        let ampm = if hh >= 12 { "PM" } else { "AM" };
        let h12 = match hh % 12 {
            0 => 12,
            v => v,
        };
        format!("{:02}:{:02} {}", h12, mm, ampm)
    };
    (txt, day_tag)
}

fn month_name(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

fn format_utc_offset(offset_minutes: i32) -> String {
    if offset_minutes == 0 {
        return "UTC".into();
    }
    let sign = if offset_minutes >= 0 { "+" } else { "-" };
    let abs = offset_minutes.abs();
    if abs % 60 == 0 {
        format!("UTC{sign}{}", abs / 60)
    } else {
        format!("UTC{sign}{}:{:02}", abs / 60, abs % 60)
    }
}

pub(super) fn draw_clock_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    cal_year: i32,
    cal_month: u32,
    adding_world_clock: bool,
) {
    let sec_lbl = if input.cfg.dock.clock_show_seconds {
        "Dock Sec: On"
    } else {
        "Dock Sec: Off"
    };
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Time & Calendar",
        Some((sec_lbl, PopupHitKind::ToggleClockSeconds)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };

    let time_str = if input.cfg.dock.clock_24h {
        format!("{:02}:{:02}:{:02}", local.wHour, local.wMinute, local.wSecond)
    } else {
        let ampm = if local.wHour >= 12 { "PM" } else { "AM" };
        let h12 = match local.wHour % 12 {
            0 => 12,
            v => v,
        };
        format!("{:02}:{:02}:{:02} {}", h12, local.wMinute, local.wSecond, ampm)
    };
    let date_str = format!(
        "{} {}, {}",
        month_name(u32::from(local.wMonth)),
        local.wDay,
        local.wYear
    );

    let clock_h = 64.0;
    draw_glass_pill(s.ctx, [px, py, pw, clock_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &time_str,
        [px + 14.0, py + 7.0, pw - 28.0, 32.0],
        25.0,
        700,
        pri,
        false,
        false,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &date_str,
        [px + 14.0, py + 39.0, pw - 28.0, 18.0],
        11.4,
        500,
        sec,
        false,
        false,
    );

    // Monthly calendar
    let cal_y = py + clock_h + 10.0;
    let cal_h = 186.0;
    draw_glass_pill(s.ctx, [px, cal_y, pw, cal_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{} {}", month_name(cal_month), cal_year),
        [px + 12.0, cal_y + 8.0, pw - 120.0, 18.0],
        12.0,
        600,
        pri,
        false,
        false,
    );

    for (btn_rect, lbl, kind) in [
        ([px + pw - 96.0, cal_y + 7.0, 22.0, 20.0], "<", PopupHitKind::CalendarPrevMonth),
        ([px + pw - 71.0, cal_y + 7.0, 42.0, 20.0], "Today", PopupHitKind::CalendarToday),
        ([px + pw - 26.0, cal_y + 7.0, 22.0, 20.0], ">", PopupHitKind::CalendarNextMonth),
    ] {
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, btn_rect));
        draw_glass_pill(
            s.ctx,
            btn_rect,
            6.0,
            surface_fill(input.tokens, if hov { 0.16 } else { 0.08 }),
            line,
            0.7,
        );
        draw_text_centered(s.ctx, s.dwrite, lbl, btn_rect, 9.8, 600, pri);
        s.hits.push(PopupHit {
            rect: btn_rect,
            kind,
        });
    }

    let col_w = (pw - 20.0) / 7.0;
    let grid_x = px + 10.0;
    for (idx, wd) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            wd,
            [grid_x + idx as f32 * col_w, cal_y + 32.0, col_w, 16.0],
            9.6,
            600,
            sec,
        );
    }

    let cells = calendar_month_cells(cal_year, cal_month);
    let is_cur_month = cal_year == i32::from(local.wYear) && cal_month == u32::from(local.wMonth);
    for (slot, day_opt) in cells.iter().enumerate() {
        let Some(day) = day_opt else {
            continue;
        };
        let col = slot % 7;
        let row = slot / 7;
        let cr = [
            grid_x + col as f32 * col_w + 2.0,
            cal_y + 50.0 + row as f32 * 21.5,
            col_w - 4.0,
            19.5,
        ];
        let is_today = is_cur_month && *day == u32::from(local.wDay);
        if is_today {
            draw_glass_pill(
                s.ctx,
                cr,
                7.0,
                [accent[0], accent[1], accent[2], 0.28],
                [accent[0], accent[1], accent[2], 0.55],
                0.85,
            );
        }
        draw_text_centered(
            s.ctx,
            s.dwrite,
            &day.to_string(),
            cr,
            10.4,
            if is_today { 700 } else { 500 },
            if is_today { pri } else { [pri[0], pri[1], pri[2], 0.88] },
        );
    }

    // World Clocks section
    let wc_y = cal_y + cal_h + 10.0;
    let wc_h = (py + ph - wc_y).max(80.0);
    draw_glass_pill(s.ctx, [px, wc_y, pw, wc_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        if adding_world_clock {
            "Select City to Add"
        } else {
            "World Clocks"
        },
        [px + 12.0, wc_y + 8.0, pw - 96.0, 16.0],
        10.6,
        600,
        sec,
        false,
        false,
    );

    let add_btn = [px + pw - 86.0, wc_y + 6.0, 76.0, 20.0];
    let add_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, add_btn));
    draw_glass_pill(
        s.ctx,
        add_btn,
        7.0,
        [accent[0], accent[1], accent[2], if add_hov { 0.26 } else { 0.16 }],
        [accent[0], accent[1], accent[2], 0.34],
        0.75,
    );
    draw_text_centered(
        s.ctx,
        s.dwrite,
        if adding_world_clock { "Done" } else { "+ Add City" },
        add_btn,
        9.8,
        600,
        pri,
    );
    s.hits.push(PopupHit {
        rect: add_btn,
        kind: PopupHitKind::ToggleAddWorldClock,
    });
    draw_hairline_h(s.ctx, px + 12.0, wc_y + 29.0, pw - 24.0, line);

    let list_y = wc_y + 34.0;
    let list_h = (wc_h - 40.0).max(40.0);

    if adding_world_clock {
        let presets = available_world_presets(&input.cfg.dock.world_clocks);
        let cols = 2;
        let rows = presets.len().div_ceil(cols);
        let chip_h = 24.0;
        let gap = 6.0;
        let total_h = rows as f32 * (chip_h + gap);
        *s.max_scroll_y = (total_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let chip_w = (pw - 26.0 - gap) * 0.5;
        for (i, p) in presets.iter().enumerate() {
            let r = i / cols;
            let c = i % cols;
            let x = px + 12.0 + c as f32 * (chip_w + gap);
            let y = list_y + r as f32 * (chip_h + gap) - *s.scroll_y;
            if y + chip_h < list_y || y > list_y + list_h - 4.0 {
                continue;
            }
            let cr = [x, y, chip_w, chip_h];
            let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, cr));
            draw_glass_pill(
                s.ctx,
                cr,
                7.0,
                surface_fill(input.tokens, if hov { 0.14 } else { 0.06 }),
                line,
                0.7,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{} ({})", p.city, format_utc_offset(p.utc_offset_minutes)),
                [cr[0] + 8.0, cr[1] + 4.0, cr[2] - 16.0, 16.0],
                9.8,
                500,
                pri,
                false,
                true,
            );
            s.hits.push(PopupHit {
                rect: cr,
                kind: PopupHitKind::AddWorldClockPreset(i),
            });
        }
        return;
    }

    let clocks = &input.cfg.dock.world_clocks;
    let row_h = 28.0;
    *s.max_scroll_y = (clocks.len() as f32 * row_h - list_h).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    if clocks.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Click '+ Add City' to pin world clocks",
            [px + 12.0, list_y, pw - 24.0, list_h],
            10.8,
            500,
            sec,
        );
        return;
    }

    for (i, entry) in clocks.iter().enumerate() {
        let ry = list_y + i as f32 * row_h - *s.scroll_y;
        if ry + row_h < list_y || ry > list_y + list_h - 6.0 {
            continue;
        }
        let (t_str, day_tag) = format_world_clock_time(
            utc.wHour,
            utc.wMinute,
            utc.wSecond,
            entry.utc_offset_minutes,
            input.cfg.dock.clock_24h,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &entry.city,
            [px + 12.0, ry + 5.0, 118.0, 18.0],
            11.4,
            600,
            pri,
            false,
            true,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{} · {}", format_utc_offset(entry.utc_offset_minutes), day_tag),
            [px + 132.0, ry + 6.0, 96.0, 16.0],
            9.6,
            400,
            sec,
            false,
            true,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &t_str,
            [px + pw - 96.0, ry + 5.0, 62.0, 18.0],
            11.6,
            700,
            pri,
            true,
            false,
        );
        let del_r = [px + pw - 28.0, ry + 4.0, 18.0, 18.0];
        let del_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, del_r));
        if del_hov {
            draw_glass_pill(s.ctx, del_r, 5.0, [0.95, 0.35, 0.40, 0.28], [0.0; 4], 0.0);
        }
        draw_text_centered(s.ctx, s.dwrite, "x", del_r, 9.8, 600, sec);
        s.hits.push(PopupHit {
            rect: del_r,
            kind: PopupHitKind::RemoveWorldClock(i),
        });
    }
}
