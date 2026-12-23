use miniglass_core::{BatteryPoint, DeviceType, ThemeTokens};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
};

use crate::d2d_helpers::{d2d_color, draw_glass_pill};
use crate::tokens::{hairline_color, surface_fill};

unsafe fn round_stroke(d2d_factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle> {
    d2d_factory
        .CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        )
        .ok()
        .map(Into::into)
}

#[allow(clippy::too_many_arguments)]
pub fn battery_status_color(
    pct: u8,
    is_charging: bool,
    is_asleep: bool,
    low_th: u8,
    crit_th: u8,
    tokens: &ThemeTokens,
    _accent: [f32; 4],
    pulse_alpha: f32,
) -> [f32; 4] {
    let mut c = if is_charging {
        if tokens.dark {
            [0.24, 0.76, 0.98, 0.96]
        } else {
            [0.02, 0.52, 0.78, 0.96]
        }
    } else if pct <= crit_th {
        let a = (0.78 + 0.22 * pulse_alpha.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if tokens.dark {
            [0.96, 0.34, 0.34, a]
        } else {
            [0.86, 0.20, 0.20, a]
        }
    } else if pct <= low_th {
        if tokens.dark {
            [0.96, 0.64, 0.14, 0.95]
        } else {
            [0.84, 0.50, 0.04, 0.95]
        }
    } else if pct <= 50 {
        if tokens.dark {
            [0.54, 0.82, 0.22, 0.92]
        } else {
            [0.36, 0.64, 0.10, 0.92]
        }
    } else if tokens.dark {
        [0.20, 0.82, 0.48, 0.92]
    } else {
        [0.10, 0.64, 0.36, 0.92]
    };

    if is_asleep && !is_charging {
        c[3] *= 0.55;
    }
    c
}

pub fn draw_peripheral_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    device_type: DeviceType,
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let sz = rect[2].min(rect[3]);
    if sz <= 2.0 {
        return;
    }
    let sw = (sz * 0.10).clamp(1.1, 1.8);

    unsafe {
        let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) else {
            return;
        };
        let stroke = round_stroke(d2d_factory);
        let st_ref = stroke.as_ref();

        match device_type {
            DeviceType::Headset => {
                let r = sz * 0.34;
                let arc_cy = cy - sz * 0.04;
                if let Ok(path) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = path.Open() {
                        sink.BeginFigure(
                            D2D_POINT_2F {
                                x: cx - r,
                                y: arc_cy,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        for i in 1..=12 {
                            let angle =
                                std::f32::consts::PI + (std::f32::consts::PI * i as f32 / 12.0);
                            sink.AddLine(D2D_POINT_2F {
                                x: cx + r * angle.cos(),
                                y: arc_cy + r * 0.82 * angle.sin(),
                            });
                        }
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        if sink.Close().is_ok() {
                            ctx.DrawGeometry(&path, &brush, sw, st_ref);
                        }
                    }
                }
                let cup_w = (sz * 0.20).max(2.4);
                let cup_h = (sz * 0.40).max(4.5);
                let cup_r = cup_w * 0.45;
                draw_glass_pill(
                    ctx,
                    [cx - r - cup_w * 0.35, cy - cup_h * 0.25, cup_w, cup_h],
                    cup_r,
                    color,
                    [0.0; 4],
                    0.0,
                );
                draw_glass_pill(
                    ctx,
                    [cx + r - cup_w * 0.65, cy - cup_h * 0.25, cup_w, cup_h],
                    cup_r,
                    color,
                    [0.0; 4],
                    0.0,
                );
            }
            DeviceType::Mouse => {
                let mw = sz * 0.54;
                let mh = sz * 0.82;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - mw * 0.5,
                        top: cy - mh * 0.5,
                        right: cx + mw * 0.5,
                        bottom: cy + mh * 0.5,
                    },
                    radiusX: mw * 0.48,
                    radiusY: mw * 0.48,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: cx,
                        y: cy - mh * 0.34,
                    },
                    D2D_POINT_2F {
                        x: cx,
                        y: cy - mh * 0.04,
                    },
                    &brush,
                    (sw * 0.9).max(1.0),
                    st_ref,
                );
            }
            DeviceType::Keyboard => {
                let kw = sz * 0.90;
                let kh = sz * 0.58;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - kw * 0.5,
                        top: cy - kh * 0.5,
                        right: cx + kw * 0.5,
                        bottom: cy + kh * 0.5,
                    },
                    radiusX: sz * 0.14,
                    radiusY: sz * 0.14,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                for dx in [-sz * 0.22, 0.0, sz * 0.22] {
                    for dy in [-sz * 0.10, sz * 0.10] {
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: cx + dx,
                                    y: cy + dy,
                                },
                                radiusX: sz * 0.05,
                                radiusY: sz * 0.05,
                            },
                            &brush,
                        );
                    }
                }
            }
            DeviceType::Gamepad => {
                let pw = sz * 0.88;
                let ph = sz * 0.58;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - pw * 0.5,
                        top: cy - ph * 0.5,
                        right: cx + pw * 0.5,
                        bottom: cy + ph * 0.5,
                    },
                    radiusX: ph * 0.45,
                    radiusY: ph * 0.45,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx - pw * 0.24,
                            y: cy,
                        },
                        radiusX: sz * 0.09,
                        radiusY: sz * 0.09,
                    },
                    &brush,
                );
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx + pw * 0.24,
                            y: cy,
                        },
                        radiusX: sz * 0.08,
                        radiusY: sz * 0.08,
                    },
                    &brush,
                );
            }
            DeviceType::VRHeadset => {
                let vw = sz * 0.88;
                let vh = sz * 0.52;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - vw * 0.5,
                        top: cy - vh * 0.5,
                        right: cx + vw * 0.5,
                        bottom: cy + vh * 0.5,
                    },
                    radiusX: sz * 0.18,
                    radiusY: sz * 0.18,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: cx - vw * 0.22,
                        y: cy + vh * 0.45,
                    },
                    D2D_POINT_2F { x: cx, y: cy + vh * 0.12 },
                    &brush,
                    sw,
                    st_ref,
                );
                ctx.DrawLine(
                    D2D_POINT_2F { x: cx, y: cy + vh * 0.12 },
                    D2D_POINT_2F {
                        x: cx + vw * 0.22,
                        y: cy + vh * 0.45,
                    },
                    &brush,
                    sw,
                    st_ref,
                );
            }
            DeviceType::Wheel => {
                let r = sz * 0.38;
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: r,
                        radiusY: r,
                    },
                    &brush,
                    sw,
                    st_ref,
                );
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.10,
                        radiusY: sz * 0.10,
                    },
                    &brush,
                );
                ctx.DrawLine(
                    D2D_POINT_2F { x: cx - r, y: cy },
                    D2D_POINT_2F { x: cx + r, y: cy },
                    &brush,
                    sw,
                    st_ref,
                );
            }
            DeviceType::Camera => {
                let cw = sz * 0.84;
                let ch = sz * 0.56;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - cw * 0.5,
                        top: cy - ch * 0.5,
                        right: cx + cw * 0.5,
                        bottom: cy + ch * 0.5,
                    },
                    radiusX: sz * 0.12,
                    radiusY: sz * 0.12,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.16,
                        radiusY: sz * 0.16,
                    },
                    &brush,
                    sw,
                    st_ref,
                );
            }
            DeviceType::Phone => {
                let pw = sz * 0.52;
                let ph = sz * 0.84;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - pw * 0.5,
                        top: cy - ph * 0.5,
                        right: cx + pw * 0.5,
                        bottom: cy + ph * 0.5,
                    },
                    radiusX: sz * 0.14,
                    radiusY: sz * 0.14,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                let bar_h = (sw * 0.85).max(1.0);
                let speaker_w = pw * 0.36;
                let speaker = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - speaker_w * 0.5,
                        top: cy - ph * 0.34 - bar_h * 0.5,
                        right: cx + speaker_w * 0.5,
                        bottom: cy - ph * 0.34 + bar_h * 0.5,
                    },
                    radiusX: 0.5,
                    radiusY: 0.5,
                };
                ctx.FillRoundedRectangle(&speaker, &brush);
                let home_w = pw * 0.44;
                let home = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - home_w * 0.5,
                        top: cy + ph * 0.35 - bar_h * 0.5,
                        right: cx + home_w * 0.5,
                        bottom: cy + ph * 0.35 + bar_h * 0.5,
                    },
                    radiusX: 0.5,
                    radiusY: 0.5,
                };
                ctx.FillRoundedRectangle(&home, &brush);
            }
            DeviceType::Unknown => {
                let bs = sz * 0.68;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - bs * 0.5,
                        top: cy - bs * 0.5,
                        right: cx + bs * 0.5,
                        bottom: cy + bs * 0.5,
                    },
                    radiusX: sz * 0.18,
                    radiusY: sz * 0.18,
                };
                ctx.DrawRoundedRectangle(&rr, &brush, sw, st_ref);
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.09,
                        radiusY: sz * 0.09,
                    },
                    &brush,
                );
            }
        }
    }
}

pub fn draw_charging_bolt_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let [x, y, w, h] = rect;
    unsafe {
        if let (Ok(path), Ok(brush)) = (
            d2d_factory.CreatePathGeometry(),
            ctx.CreateSolidColorBrush(&d2d_color(color), None),
        ) {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(
                    D2D_POINT_2F {
                        x: x + w * 0.62,
                        y: y + h * 0.06,
                    },
                    D2D1_FIGURE_BEGIN_FILLED,
                );
                sink.AddLine(D2D_POINT_2F {
                    x: x + w * 0.20,
                    y: y + h * 0.54,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: x + w * 0.48,
                    y: y + h * 0.54,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: x + w * 0.36,
                    y: y + h * 0.94,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: x + w * 0.80,
                    y: y + h * 0.44,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: x + w * 0.52,
                    y: y + h * 0.44,
                });
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    ctx.FillGeometry(&path, &brush, None);
                }
            }
        }
    }
}

pub fn compute_battery_fill_width(max_inner_w: f32, pct: u8) -> f32 {
    if pct == 0 || max_inner_w <= 0.5 {
        return 0.0;
    }
    let ratio = pct.min(100) as f32 / 100.0;
    let min_w = (max_inner_w * 0.08).clamp(1.2, 2.2).min(max_inner_w);
    (max_inner_w * ratio).max(min_w).min(max_inner_w)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_battery_meter(
    ctx: &ID2D1DeviceContext,
    _d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    pct: u8,
    is_charging: bool,
    is_asleep: bool,
    low_th: u8,
    crit_th: u8,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    pulse_alpha: f32,
) {
    let pct_clamped = pct.min(100);
    let fill_col = battery_status_color(
        pct_clamped,
        is_charging,
        is_asleep,
        low_th,
        crit_th,
        tokens,
        accent,
        pulse_alpha,
    );

    let nub_w = 1.8;
    let body_w = (rect[2] - nub_w - 1.0).max(8.0);
    let body_h = rect[3].max(6.0);
    let body_r = (body_h * 0.26).clamp(2.0, 4.0);
    let body = [rect[0], rect[1], body_w, body_h];

    let shell_bg = surface_fill(tokens, 0.10);
    let shell_border = hairline_color(tokens, if is_asleep { 0.16 } else { 0.28 });
    draw_glass_pill(ctx, body, body_r, shell_bg, shell_border, 1.0);

    let nub_h = (body_h * 0.44).max(3.5);
    let nub_rect = [
        rect[0] + body_w + 1.0,
        rect[1] + (body_h - nub_h) * 0.5,
        nub_w,
        nub_h,
    ];
    draw_glass_pill(ctx, nub_rect, 0.9, shell_border, [0.0; 4], 0.0);

    let pad = 1.6;
    let max_inner_w = (body_w - pad * 2.0).max(0.0);
    let inner_h = (body_h - pad * 2.0).max(2.0);
    let fill_w = compute_battery_fill_width(max_inner_w, pct_clamped);
    if fill_w > 0.0 {
        let fill_rect = [rect[0] + pad, rect[1] + pad, fill_w, inner_h];
        let fill_r = ((body_r - 1.0).max(1.0))
            .min(fill_w * 0.5)
            .min(inner_h * 0.5);
        draw_glass_pill(
            ctx,
            fill_rect,
            fill_r,
            fill_col,
            [0.0; 4],
            0.0,
        );
    }
}

pub fn draw_battery_sparkline(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    points: &[BatteryPoint],
    line_color: [f32; 4],
    tokens: &ThemeTokens,
) {
    if rect[2] <= 8.0 || rect[3] <= 8.0 || points.len() < 2 {
        return;
    }
    let [x, y, w, h] = rect;
    let pad = 2.0;
    let px = x + pad;
    let py = y + pad;
    let pw = (w - pad * 2.0).max(4.0);
    let ph = (h - pad * 2.0).max(4.0);

    unsafe {
        // Horizontal 25%, 50%, 75% guide hairlines
        if let Ok(guide_brush) =
            ctx.CreateSolidColorBrush(&d2d_color(hairline_color(tokens, 0.12)), None)
        {
            for frac in [0.25f32, 0.50, 0.75] {
                let gy = py + ph * frac;
                ctx.DrawLine(
                    D2D_POINT_2F { x: px, y: gy },
                    D2D_POINT_2F { x: px + pw, y: gy },
                    &guide_brush,
                    0.75,
                    None,
                );
            }
        }

        let min_ts = points.first().map(|p| p.timestamp_secs).unwrap_or(0);
        let max_ts = points
            .last()
            .map(|p| p.timestamp_secs)
            .unwrap_or(min_ts)
            .max(min_ts + 1);
        let ts_span = (max_ts - min_ts) as f32;

        let map_pt = |idx: usize, pt: &BatteryPoint| -> D2D_POINT_2F {
            let tx = if ts_span > 0.0 {
                (pt.timestamp_secs.saturating_sub(min_ts) as f32) / ts_span
            } else {
                idx as f32 / (points.len() - 1).max(1) as f32
            };
            let ty = 1.0 - (pt.percentage.min(100) as f32 / 100.0);
            D2D_POINT_2F {
                x: px + tx.clamp(0.0, 1.0) * pw,
                y: py + ty.clamp(0.0, 1.0) * ph,
            }
        };

        if let (Ok(path), Ok(brush)) = (
            d2d_factory.CreatePathGeometry(),
            ctx.CreateSolidColorBrush(&d2d_color(line_color), None),
        ) {
            if let Ok(sink) = path.Open() {
                let first = map_pt(0, &points[0]);
                sink.BeginFigure(first, D2D1_FIGURE_BEGIN_HOLLOW);
                for (idx, pt) in points.iter().enumerate().skip(1) {
                    sink.AddLine(map_pt(idx, pt));
                }
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    let st = round_stroke(d2d_factory);
                    ctx.DrawGeometry(&path, &brush, 1.5, st.as_ref());
                }
            }
            let last = map_pt(points.len() - 1, &points[points.len() - 1]);
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: last,
                    radiusX: 2.4,
                    radiusY: 2.4,
                },
                &brush,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::ThemeId;

    #[test]
    fn battery_status_color_respects_thresholds_charging_and_sleep() {
        let dark = ThemeTokens::from_preset(ThemeId::LiquidGlass);
        let light = ThemeTokens::from_preset(ThemeId::CrystalLight);
        let accent = [0.4, 0.7, 1.0, 1.0];

        let high = battery_status_color(85, false, false, 20, 10, &dark, accent, 0.0);
        let low = battery_status_color(18, false, false, 20, 10, &dark, accent, 0.0);
        let crit = battery_status_color(5, false, false, 20, 10, &dark, accent, 1.0);
        let chg_light = battery_status_color(40, true, false, 20, 10, &light, accent, 0.0);
        let asleep = battery_status_color(85, false, true, 20, 10, &dark, accent, 0.0);

        assert!(high[1] > high[0]);
        assert!(low[0] > low[2]);
        assert!(crit[0] > crit[1]);
        assert!(chg_light[2] > chg_light[0]);
        assert!(asleep[3] < high[3]);
    }

    #[test]
    fn battery_fill_width_scales_proportionally_below_fifty_percent() {
        let max_inner_w = 14.0;
        assert_eq!(compute_battery_fill_width(max_inner_w, 0), 0.0);

        let w5 = compute_battery_fill_width(max_inner_w, 5);
        assert!(
            (1.2..2.5).contains(&w5),
            "5% fill width should be a small sliver, got {w5}"
        );

        let w20 = compute_battery_fill_width(max_inner_w, 20);
        assert!((w20 - 2.8).abs() < 0.05 && w20 < 3.5, "20% fill width should be ~2.8, got {w20}");

        let w50 = compute_battery_fill_width(max_inner_w, 50);
        assert!((w50 - 7.0).abs() < 0.05, "50% fill width should be ~7.0, got {w50}");

        let w100 = compute_battery_fill_width(max_inner_w, 100);
        assert!((w100 - max_inner_w).abs() < 0.01, "100% fill width should equal max_inner_w, got {w100}");
    }
}
