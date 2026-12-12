use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{month_short_name, weekday_short_name, Language};
use miniglass_core::ThemeTokens;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color,
};

use crate::state::{days_in_month, weekday_mon0};

pub(crate) fn format_widget_clock_date(
    dow: u16,
    month: u16,
    day: u16,
    year: u16,
    lang: Language,
) -> (&'static str, String) {
    let weekday_s = weekday_short_name(lang, dow);
    let date_s = format!("{} {}, {}", month_short_name(lang, month), day, year);
    (weekday_s, date_s)
}

pub(super) fn draw_clock_calendar_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    lang: Language,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let subtle_divider = hairline_color(tokens, 0.08);

    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let clock_s = format!("{:02}:{:02}", st.wHour, st.wMinute);
    let (weekday_s, date_s) =
        format_widget_clock_date(st.wDayOfWeek, st.wMonth, st.wDay, st.wYear, lang);

    draw_text(
        ctx,
        dwrite,
        &clock_s,
        [ix, iy - 4.0, iw * 0.54, 42.0],
        35.0,
        600,
        text_pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        weekday_s,
        [ix + iw * 0.48, iy + 3.0, iw * 0.52, 18.0],
        12.0,
        600,
        accent,
        true,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        &date_s,
        [ix + iw * 0.44, iy + 20.0, iw * 0.56, 17.0],
        11.5,
        500,
        text_sec,
        true,
        false,
    );
    draw_hairline_h(ctx, ix, iy + 47.0, iw, subtle_divider);

    let dows = [1u16, 2, 3, 4, 5, 6, 0];
    let cell_w = iw / 7.0;
    let header_y = iy + 55.0;
    let weekend_col = [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.65];
    for (i, dow) in dows.iter().enumerate() {
        let col = if i >= 5 { weekend_col } else { text_sec };
        let label = weekday_short_name(lang, *dow);
        draw_text_centered(
            ctx,
            dwrite,
            label,
            [ix + i as f32 * cell_w, header_y, cell_w, 18.0],
            9.6,
            600,
            col,
        );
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
        draw_text_centered(
            ctx,
            dwrite,
            &d.to_string(),
            cr,
            12.0,
            if is_today { 600 } else { 400 },
            day_col,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_calendar_date_formats_localized_weekday_and_month() {
        let (en_wd, en_date) = format_widget_clock_date(1, 1, 5, 2026, Language::En);
        assert_eq!(en_wd, "Mon");
        assert_eq!(en_date, "Jan 5, 2026");

        let (es_wd, es_date) = format_widget_clock_date(1, 1, 5, 2026, Language::Es);
        assert_eq!(es_wd, weekday_short_name(Language::Es, 1));
        assert_eq!(
            es_date,
            format!("{} 5, 2026", month_short_name(Language::Es, 1))
        );
        assert_ne!(es_wd, en_wd);
        assert_ne!(es_date, en_date);

        let (ja_wd, ja_date) = format_widget_clock_date(0, 12, 25, 2026, Language::Ja);
        assert_eq!(ja_wd, weekday_short_name(Language::Ja, 0));
        assert_eq!(
            ja_date,
            format!("{} 25, 2026", month_short_name(Language::Ja, 12))
        );
        assert_ne!(ja_wd, weekday_short_name(Language::En, 0));
        assert_ne!(ja_date, "Dec 25, 2026");
    }
}
