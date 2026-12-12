use miniglass_render::{
    draw_glass_pill, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use crate::widgets_render::draw_weather_icon;

use super::{draw_popup_header, PopupDrawState, PopupHitKind, PopupRenderContext};

pub(super) fn draw_weather_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let w = input.weather;
    let loc_title = if w.location.trim().is_empty() {
        "Weather Forecast"
    } else {
        w.location.as_str()
    };
    let (px, py, pw, _) = draw_popup_header(
        s,
        input.tokens,
        loc_title,
        Some(("Refresh", PopupHitKind::RefreshWeather)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let hero_h = 88.0;
    draw_glass_pill(s.ctx, [px, py, pw, hero_h], 14.0, soft, line, 0.8);
    draw_weather_icon(
        s.ctx,
        s.d2d_factory,
        [px + 14.0, py + 17.0, 52.0, 52.0],
        w.condition,
        w.is_day,
        accent,
        pri,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &w.temp_label(),
        [px + 76.0, py + 12.0, 108.0, 38.0],
        28.0,
        700,
        pri,
        false,
        false,
    );
    let cond_lbl = if w.available {
        format!(
            "{} · {}",
            w.condition.label(),
            if w.is_day { "Day" } else { "Night" }
        )
    } else {
        "Fetching forecast...".into()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &cond_lbl,
        [px + 76.0, py + 52.0, pw - 90.0, 18.0],
        11.8,
        500,
        sec,
        false,
        true,
    );
    if w.available {
        let stats = format!(
            "Feels {}° · {}% · {:.0} km/h",
            w.apparent_temperature.round() as i32,
            w.humidity,
            w.wind_kmh
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &stats,
            [px + 168.0, py + 21.0, pw - 180.0, 18.0],
            10.4,
            500,
            sec,
            true,
            true,
        );
    }

    // Hourly forecast strip
    let hr_y = py + hero_h + 10.0;
    let hr_h = 84.0;
    draw_glass_pill(s.ctx, [px, hr_y, pw, hr_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        "Hourly",
        [px + 12.0, hr_y + 7.0, 120.0, 14.0],
        10.2,
        600,
        sec,
        false,
        false,
    );
    let hr_count = w.hourly.len().min(6);
    if hr_count > 0 {
        let col_w = (pw - 16.0) / hr_count as f32;
        for (i, h) in w.hourly.iter().take(hr_count).enumerate() {
            let cx = px + 8.0 + i as f32 * col_w;
            draw_text_centered(
                s.ctx,
                s.dwrite,
                &h.hour_label,
                [cx, hr_y + 23.0, col_w, 14.0],
                9.6,
                500,
                sec,
            );
            draw_weather_icon(
                s.ctx,
                s.d2d_factory,
                [cx + (col_w - 20.0) * 0.5, hr_y + 39.0, 20.0, 20.0],
                h.condition,
                h.is_day,
                accent,
                pri,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                &format!("{}°", h.temperature.round() as i32),
                [cx, hr_y + 62.0, col_w, 16.0],
                11.0,
                600,
                pri,
            );
        }
    } else {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Hourly data updates momentarily...",
            [px + 12.0, hr_y + 28.0, pw - 24.0, 44.0],
            11.0,
            500,
            sec,
        );
    }

    // 5-Day Forecast
    let dy_y = hr_y + hr_h + 10.0;
    let dy_h = 152.0;
    draw_glass_pill(s.ctx, [px, dy_y, pw, dy_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        "5-Day Forecast",
        [px + 12.0, dy_y + 7.0, 140.0, 14.0],
        10.2,
        600,
        sec,
        false,
        false,
    );

    if w.daily.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Forecast loading...",
            [px + 12.0, dy_y + 28.0, pw - 24.0, 110.0],
            11.2,
            500,
            sec,
        );
        return;
    }

    let global_min = w
        .daily
        .iter()
        .map(|d| d.temp_min)
        .fold(f32::INFINITY, f32::min);
    let global_max = w
        .daily
        .iter()
        .map(|d| d.temp_max)
        .fold(f32::NEG_INFINITY, f32::max);
    let span = (global_max - global_min).max(1.0);

    for (i, d) in w.daily.iter().take(5).enumerate() {
        let ry = dy_y + 26.0 + i as f32 * 24.0;
        draw_text(
            s.ctx,
            s.dwrite,
            &d.day_label,
            [px + 12.0, ry + 3.0, 56.0, 18.0],
            11.2,
            if i == 0 { 600 } else { 500 },
            pri,
            false,
            false,
        );
        draw_weather_icon(
            s.ctx,
            s.d2d_factory,
            [px + 72.0, ry + 2.0, 18.0, 18.0],
            d.condition,
            true,
            accent,
            pri,
        );
        if d.precip_prob > 0 {
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{}%", d.precip_prob),
                [px + 94.0, ry + 3.0, 34.0, 16.0],
                9.8,
                600,
                [accent[0].max(0.45), accent[1].max(0.75), 1.0, 0.95],
                false,
                false,
            );
        }
        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{}°", d.temp_min.round() as i32),
            [px + 132.0, ry + 3.0, 34.0, 18.0],
            10.8,
            500,
            sec,
            true,
            false,
        );

        let bar_x = px + 174.0;
        let bar_w = (pw - 224.0).max(40.0);
        let bar_y = ry + 9.0;
        draw_glass_pill(
            s.ctx,
            [bar_x, bar_y, bar_w, 4.5],
            2.25,
            surface_fill(input.tokens, 0.14),
            [0.0; 4],
            0.0,
        );
        let lo_frac = ((d.temp_min - global_min) / span).clamp(0.0, 1.0);
        let hi_frac = ((d.temp_max - global_min) / span).clamp(lo_frac, 1.0);
        let fill_x = bar_x + bar_w * lo_frac;
        let fill_w = (bar_w * (hi_frac - lo_frac)).max(6.0);
        draw_glass_pill(
            s.ctx,
            [fill_x, bar_y, fill_w, 4.5],
            2.25,
            accent,
            [0.0; 4],
            0.0,
        );

        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{}°", d.temp_max.round() as i32),
            [px + pw - 44.0, ry + 3.0, 32.0, 18.0],
            11.0,
            600,
            pri,
            true,
            false,
        );
    }
}
