use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{HardwareSnapshot, ThemeTokens};
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use crate::chrome::draw_glowing_progress_bar;

pub(super) fn draw_system_monitor_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    lang: Language,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let track_fill = surface_fill(tokens, 0.08);

    draw_text(
        ctx,
        dwrite,
        tr(lang, "widgets.system_monitor"),
        [ix, iy, iw * 0.58, 20.0],
        14.0,
        600,
        text_pri,
        false,
        false,
    );
    let net_label = format!("Net {:.0} KB/s", hw.net_kb_per_sec);
    let net_pill = [ix + iw - 92.0, iy, 92.0, 19.0];
    draw_glass_pill(
        ctx,
        net_pill,
        9.5,
        surface_fill(tokens, 0.07),
        [0.0; 4],
        0.0,
    );
    draw_text_centered(ctx, dwrite, &net_label, net_pill, 10.0, 500, text_sec);
    draw_hairline_h(ctx, ix, iy + 25.0, iw, hairline_color(tokens, 0.07));

    let rows = [
        ("CPU", hw.cpu_percent, format!("{:.0}%", hw.cpu_percent)),
        (
            "RAM",
            hw.ram_percent,
            format!("{:.1} / {:.0} GB", hw.ram_used_gb, hw.ram_total_gb),
        ),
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
        draw_text(
            ctx,
            dwrite,
            lbl,
            [ix, ry, 50.0, 16.0],
            11.5,
            600,
            text_sec,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            &val,
            [ix + 52.0, ry, iw - 52.0, 16.0],
            11.5,
            600,
            text_pri,
            true,
            false,
        );
        draw_glowing_progress_bar(
            ctx,
            [ix, ry + 18.0, iw, 4.5],
            pct / 100.0,
            track_fill,
            bar_col,
            false,
        );
        ry += row_step;
    }
}
