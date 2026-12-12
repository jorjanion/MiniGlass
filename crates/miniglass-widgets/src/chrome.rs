use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, D2D1_CAP_STYLE_ROUND, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS,
};

use miniglass_core::ThemeTokens;
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, d2d_color, draw_close_icon, draw_glass_pill, GlassUniforms, UiTokens,
};

use crate::state::{WidgetHit, WidgetHitAction};

#[allow(clippy::too_many_arguments)]
pub(crate) fn make_widget_glass_uniform(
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_edit_chrome(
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
        tokens
            .corner_radius
            .min((dip_w - pad * 2.0).min(dip_h - pad * 2.0) * 0.45),
        [0.0; 4],
        [accent[0], accent[1], accent[2], 0.72],
        1.4,
    );
    let close_r = [dip_w - pad - 28.0, pad + 6.0, 22.0, 22.0];
    draw_glass_pill(ctx, close_r, 11.0, [0.88, 0.26, 0.32, 0.90], [0.0; 4], 0.0);
    draw_close_icon(ctx, d2d_factory, close_r, [1.0; 4]);
    hits.push(WidgetHit {
        rect: close_r,
        action: WidgetHitAction::CloseWidget,
    });

    let res_r = [dip_w - pad - 22.0, dip_h - pad - 22.0, 16.0, 16.0];
    draw_resize_grip(
        ctx,
        d2d_factory,
        res_r,
        [accent[0], accent[1], accent[2], 0.85],
    );
    hits.push(WidgetHit {
        rect: res_r,
        action: WidgetHitAction::ResizeCorner,
    });
}

pub(crate) fn draw_glowing_progress_bar(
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
        draw_glass_pill(
            ctx,
            [kx, ky, kd, kd],
            kd * 0.5,
            [0.98, 0.99, 1.0, 0.96],
            [0.0; 4],
            0.0,
        );
    }
}

pub(crate) fn draw_plus_icon(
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
        ctx.DrawLine(
            D2D_POINT_2F { x: cx - arm, y: cy },
            D2D_POINT_2F { x: cx + arm, y: cy },
            &brush,
            1.6,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx, y: cy - arm },
            D2D_POINT_2F { x: cx, y: cy + arm },
            &brush,
            1.6,
            &stroke,
        );
    }
}

pub(crate) fn draw_resize_grip(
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
        ctx.DrawLine(
            D2D_POINT_2F { x: x1 - 9.0, y: y1 },
            D2D_POINT_2F { x: x1, y: y1 - 9.0 },
            &brush,
            1.6,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: x1 - 4.5, y: y1 },
            D2D_POINT_2F { x: x1, y: y1 - 4.5 },
            &brush,
            1.6,
            &stroke,
        );
    }
}

pub(crate) fn draw_equalizer_bars(ctx: &ID2D1DeviceContext, rect: [f32; 4], color: [f32; 4]) {
    let bw = 2.6;
    let gap = 2.2;
    let heights = [rect[3] * 0.58, rect[3], rect[3] * 0.72];
    for (i, h) in heights.into_iter().enumerate() {
        let bx = rect[0] + i as f32 * (bw + gap);
        let by = rect[1] + (rect[3] - h);
        draw_glass_pill(ctx, [bx, by, bw, h], 1.3, color, [0.0; 4], 0.0);
    }
}

pub(crate) fn measure_text_width(
    dwrite: &IDWriteFactory,
    text: &str,
    size: f32,
    max_w: f32,
) -> f32 {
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
