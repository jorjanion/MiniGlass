use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::ThemeTokens;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use crate::state::{format_calc_num, CalcState, WidgetHit, WidgetHitAction};

pub(super) fn draw_calculator_widget(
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
        draw_text(
            ctx,
            dwrite,
            &expr,
            [ix + 4.0, iy - 3.0, iw - 8.0, 15.0],
            11.0,
            500,
            text_sec,
            true,
            false,
        );
    }
    let disp_size = if calc.display.len() > 10 {
        22.0
    } else if calc.display.len() > 7 {
        26.0
    } else {
        31.0
    };
    draw_text(
        ctx,
        dwrite,
        &calc.display,
        [ix + 4.0, iy + 8.0, iw - 8.0, 36.0],
        disp_size,
        600,
        text_pri,
        true,
        false,
    );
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
            let is_active_op =
                is_op && calc.pending_op.map(|c| c.to_string()).as_deref() == Some(*lbl);

            let (fill, key_txt_col, font_sz, weight) = if is_eq {
                (
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if tokens.dark { 0.72 } else { 0.90 },
                    ],
                    [0.98, 0.99, 1.0, 0.98],
                    18.0,
                    600,
                )
            } else if is_op {
                (
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if is_active_op { 0.40 } else { 0.18 },
                    ],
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
