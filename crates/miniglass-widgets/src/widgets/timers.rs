use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{tr, Language};
use miniglass_core::ThemeTokens;
use miniglass_render::{
    draw_glass_pill, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use crate::state::{TimerState, WidgetHit, WidgetHitAction};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_timer_stopwatch_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    timer: &TimerState,
    edit_mode: bool,
    lang: Language,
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
        if timer.is_stopwatch {
            "Stopwatch"
        } else {
            "Focus Timer"
        },
        [
            ix + 13.0,
            iy,
            iw - (if edit_mode { 40.0 } else { 14.0 }),
            20.0,
        ],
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
            [
                ix + step_sz + 6.0,
                iy + 22.0,
                (iw - (step_sz + 6.0) * 2.0).max(80.0),
                54.0,
            ],
            font_sz,
            600,
            text_pri,
        );
    }

    let btn_y = iy + 84.0;
    let bw = (iw - 10.0) * 0.5;
    let b1 = [ix, btn_y, bw, 32.0];
    let b2 = [ix + bw + 10.0, btn_y, bw, 32.0];
    let start_fill = [
        accent[0],
        accent[1],
        accent[2],
        if tokens.dark { 0.42 } else { 0.88 },
    ];
    draw_glass_pill(ctx, b1, 16.0, start_fill, [0.0; 4], 0.0);
    draw_glass_pill(ctx, b2, 16.0, surface_fill(tokens, 0.08), [0.0; 4], 0.0);
    draw_text_centered(
        ctx,
        dwrite,
        if timer.running { "Pause" } else { "Start" },
        b1,
        12.5,
        600,
        [0.98, 0.99, 1.0, 0.98],
    );
    draw_text_centered(ctx, dwrite, tr(lang, "common.reset"), b2, 12.5, 500, text_pri);
    hits.push(WidgetHit {
        rect: b1,
        action: WidgetHitAction::TimerStartPause,
    });
    hits.push(WidgetHit {
        rect: b2,
        action: WidgetHitAction::TimerReset,
    });

    let py = (btn_y + 42.0).min(iy + ih - 28.0);
    let pw = (iw - 18.0) / 4.0;
    let presets = [
        (
            "5m",
            5u64,
            !timer.is_stopwatch && (timer.total_secs - 300.0).abs() < 1.0,
        ),
        (
            "15m",
            15u64,
            !timer.is_stopwatch && (timer.total_secs - 900.0).abs() < 1.0,
        ),
        (
            "25m",
            25u64,
            !timer.is_stopwatch && (timer.total_secs - 1500.0).abs() < 1.0,
        ),
        ("Stopwatch", 0u64, timer.is_stopwatch),
    ];
    for (idx, (lbl, mins, active)) in presets.into_iter().enumerate() {
        let pr = [ix + idx as f32 * (pw + 6.0), py, pw, 26.0];
        let p_fill = if active {
            [
                accent[0],
                accent[1],
                accent[2],
                if tokens.dark { 0.22 } else { 0.16 },
            ]
        } else {
            surface_fill(tokens, 0.05)
        };
        let p_col = if active { text_pri } else { text_sec };
        draw_glass_pill(ctx, pr, 13.0, p_fill, [0.0; 4], 0.0);
        draw_text_centered(
            ctx,
            dwrite,
            lbl,
            pr,
            10.5,
            if active { 600 } else { 500 },
            p_col,
        );
        hits.push(WidgetHit {
            rect: pr,
            action: WidgetHitAction::TimerPreset(mins),
        });
    }
}
