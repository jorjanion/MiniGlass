use windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::{ThemeTokens, WeatherCondition, WeatherSnapshot};
use miniglass_render::d2d_helpers::{d2d_color, draw_glass_pill, draw_text_centered};

pub fn draw_weather_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    condition: WeatherCondition,
    is_day: bool,
    accent: [f32; 4],
    text_pri: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let sz = rect[2].min(rect[3]);

    let sun_col = [1.0, 0.78, 0.28, 0.96];
    let cloud_col = [text_pri[0], text_pri[1], text_pri[2], 0.88];
    let rain_col = [accent[0].max(0.38), accent[1].max(0.70), 1.0, 0.95];

    unsafe {
        let stroke = d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok();

        match condition {
            WeatherCondition::Clear => {
                if is_day {
                    if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(sun_col), None) {
                        let r = sz * 0.25;
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: cy },
                                radiusX: r,
                                radiusY: r,
                            },
                            &b,
                        );
                        if let Some(st) = stroke.as_ref() {
                            for i in 0..8 {
                                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                                let r1 = sz * 0.34;
                                let r2 = sz * 0.44;
                                ctx.DrawLine(
                                    D2D_POINT_2F {
                                        x: cx + a.cos() * r1,
                                        y: cy + a.sin() * r1,
                                    },
                                    D2D_POINT_2F {
                                        x: cx + a.cos() * r2,
                                        y: cy + a.sin() * r2,
                                    },
                                    &b,
                                    1.2,
                                    st,
                                );
                            }
                        }
                    }
                } else {
                    draw_glass_pill(
                        ctx,
                        [cx - sz * 0.24, cy - sz * 0.24, sz * 0.48, sz * 0.48],
                        sz * 0.24,
                        [0.85, 0.90, 1.0, 0.85],
                        [0.0; 4],
                        0.0,
                    );
                }
            }
            WeatherCondition::PartlyCloudy => {
                if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(sun_col), None) {
                    let r = sz * 0.19;
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: cx - sz * 0.14,
                                y: cy - sz * 0.12,
                            },
                            radiusX: r,
                            radiusY: r,
                        },
                        &b,
                    );
                }
                draw_cloud_shape(ctx, cx + sz * 0.05, cy + sz * 0.10, sz * 0.72, cloud_col);
            }
            WeatherCondition::Cloudy | WeatherCondition::Fog => {
                draw_cloud_shape(ctx, cx, cy, sz * 0.82, cloud_col);
            }
            WeatherCondition::Drizzle | WeatherCondition::Rain => {
                draw_cloud_shape(ctx, cx, cy - sz * 0.12, sz * 0.76, cloud_col);
                if let (Ok(b), Some(st)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(rain_col), None),
                    stroke.as_ref(),
                ) {
                    for dx in [-sz * 0.18, 0.0, sz * 0.18] {
                        ctx.DrawLine(
                            D2D_POINT_2F {
                                x: cx + dx,
                                y: cy + sz * 0.16,
                            },
                            D2D_POINT_2F {
                                x: cx + dx - sz * 0.06,
                                y: cy + sz * 0.36,
                            },
                            &b,
                            1.3,
                            st,
                        );
                    }
                }
            }
            WeatherCondition::Snow => {
                draw_cloud_shape(ctx, cx, cy - sz * 0.12, sz * 0.76, cloud_col);
                for dx in [-sz * 0.18, 0.0, sz * 0.18] {
                    draw_glass_pill(
                        ctx,
                        [cx + dx - 1.5, cy + sz * 0.22, 3.0, 3.0],
                        1.5,
                        [0.92, 0.96, 1.0, 0.95],
                        [0.0; 4],
                        0.0,
                    );
                }
            }
            WeatherCondition::Thunderstorm => {
                draw_cloud_shape(ctx, cx, cy - sz * 0.14, sz * 0.76, cloud_col);
                if let (Ok(b), Some(st)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(sun_col), None),
                    stroke.as_ref(),
                ) {
                    ctx.DrawLine(
                        D2D_POINT_2F {
                            x: cx + sz * 0.02,
                            y: cy + sz * 0.08,
                        },
                        D2D_POINT_2F {
                            x: cx - sz * 0.10,
                            y: cy + sz * 0.24,
                        },
                        &b,
                        1.5,
                        st,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F {
                            x: cx - sz * 0.10,
                            y: cy + sz * 0.24,
                        },
                        D2D_POINT_2F {
                            x: cx + sz * 0.08,
                            y: cy + sz * 0.40,
                        },
                        &b,
                        1.5,
                        st,
                    );
                }
            }
        }
    }
}

fn draw_cloud_shape(
    ctx: &ID2D1DeviceContext,
    cx: f32,
    cy: f32,
    w: f32,
    color: [f32; 4],
) {
    let h = w * 0.42;
    draw_glass_pill(
        ctx,
        [cx - w * 0.44, cy - h * 0.15, w * 0.88, h],
        h * 0.5,
        color,
        [0.0; 4],
        0.0,
    );
    draw_glass_pill(
        ctx,
        [cx - w * 0.26, cy - h * 0.55, w * 0.46, w * 0.46],
        w * 0.23,
        color,
        [0.0; 4],
        0.0,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn draw_weather_pill_h(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    weather: &WeatherSnapshot,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_weight: f32,
) {
    if hover_weight > 0.01 {
        let fill = [
            tokens.text_primary[0],
            tokens.text_primary[1],
            tokens.text_primary[2],
            0.09 * hover_weight,
        ];
        draw_glass_pill(ctx, rect, 10.0, fill, [0.0; 4], 0.0);
    }
    draw_weather_icon(
        ctx,
        d2d_factory,
        [rect[0] + 4.0, rect[1] + (rect[3] - 18.0) * 0.5, 18.0, 18.0],
        weather.condition,
        weather.is_day,
        accent,
        tokens.text_primary,
    );
    let temp = weather.compact_temp_label();
    draw_text_centered(
        ctx,
        dwrite,
        &temp,
        [rect[0] + 22.0, rect[1], (rect[2] - 24.0).max(20.0), rect[3]],
        11.2,
        600,
        tokens.text_primary,
    );
}

pub fn draw_tray_chevron_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    open: bool,
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let half_w = rect[2] * 0.25;
    let half_h = rect[3] * 0.14;
    let (y_edge, y_tip) = if open {
        (cy - half_h, cy + half_h)
    } else {
        (cy + half_h, cy - half_h)
    };
    unsafe {
        let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) else {
            return;
        };
        let stroke: Option<windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle> = d2d_factory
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
            .map(Into::into);
        let st_ref = stroke.as_ref();
        ctx.DrawLine(
            D2D_POINT_2F {
                x: cx - half_w,
                y: y_edge,
            },
            D2D_POINT_2F { x: cx, y: y_tip },
            &brush,
            1.7,
            st_ref,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx, y: y_tip },
            D2D_POINT_2F {
                x: cx + half_w,
                y: y_edge,
            },
            &brush,
            1.7,
            st_ref,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_weather_pill_v(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    weather: &WeatherSnapshot,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_weight: f32,
) {
    if hover_weight > 0.01 {
        let fill = [
            tokens.text_primary[0],
            tokens.text_primary[1],
            tokens.text_primary[2],
            0.09 * hover_weight,
        ];
        draw_glass_pill(ctx, rect, 9.0, fill, [0.0; 4], 0.0);
    }
    let cx = rect[0] + rect[2] * 0.5;
    draw_weather_icon(
        ctx,
        d2d_factory,
        [cx - 8.0, rect[1] + 1.0, 16.0, 15.0],
        weather.condition,
        weather.is_day,
        accent,
        tokens.text_primary,
    );
    let temp = weather.compact_temp_label();
    draw_text_centered(
        ctx,
        dwrite,
        &temp,
        [rect[0], rect[1] + 15.0, rect[2], 14.0],
        9.8,
        600,
        tokens.text_primary,
    );
}
