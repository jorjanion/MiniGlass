use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_ROUND,
    D2D1_COMBINE_MODE_EXCLUDE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId,
    PostMessageW, SetForegroundWindow, ASFW_ANY, WM_ACTIVATE, WM_NULL,
};

use miniglass_core::{
    BatterySnapshot, DeviceBattery, DockPosition, MiniGlassConfig, MonitorInfo, ThemeTokens,
    WeatherCondition, WeatherSnapshot,
};
use miniglass_render::d2d_helpers::{
    d2d_color, draw_glass_pill, draw_music_icon, draw_text_centered,
};
use miniglass_render::surface::WindowMsgCallback;
use miniglass_render::{
    battery_status_color, draw_battery_meter, draw_charging_bolt_icon, draw_hairline_v,
    draw_peripheral_icon, hairline_color, surface_fill, CompositionSurface, GlassUniforms,
    OriginTransition, OriginTransitionSample,
};

use crate::layout::DockRect;

pub(crate) fn force_foreground(hwnd: HWND) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() && fg != hwnd {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

pub(crate) fn make_deactivate_callback(flag: Arc<AtomicBool>) -> WindowMsgCallback {
    Box::new(move |hwnd, msg, wparam, _lparam| {
        if msg == WM_ACTIVATE && (wparam.0 & 0xFFFF) == 0 {
            flag.store(true, Ordering::Release);
            unsafe {
                let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            }
        }
        None
    })
}

pub(crate) struct FlyoutPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub origin_dip: [f32; 2],
    pub slide_dip: [f32; 2],
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_flyout_placement(
    monitor: &MonitorInfo,
    position: DockPosition,
    dock_rect: DockRect,
    anchor_x_dip: f32,
    anchor_y_dip: f32,
    w_dip: f32,
    h_dip: f32,
    pad_dip: f32,
) -> FlyoutPlacement {
    let scale = monitor.scale_factor.max(0.5);
    let margin = (8.0 * scale).round() as i32;
    let max_width = (monitor.width - margin * 2).max(100);
    let max_height = (monitor.height - margin * 2).max(100);
    let width = (((w_dip + pad_dip * 2.0) * scale).round() as i32).clamp(1, max_width);
    let height = (((h_dip + pad_dip * 2.0) * scale).round() as i32).clamp(1, max_height);
    let anchor_gx = dock_rect.x + (anchor_x_dip * scale).round() as i32;
    let anchor_gy = dock_rect.y + (anchor_y_dip * scale).round() as i32;
    let gap = (8.0 * scale).round() as i32;

    let (raw_x, raw_y, slide_dip) = match position {
        DockPosition::Bottom => (
            anchor_gx - width / 2,
            dock_rect.y - height + gap,
            [0.0, 12.0],
        ),
        DockPosition::Top => (
            anchor_gx - width / 2,
            dock_rect.y + dock_rect.height - gap,
            [0.0, -12.0],
        ),
        DockPosition::Left => (
            dock_rect.x + dock_rect.width - gap,
            anchor_gy - height / 2,
            [-12.0, 0.0],
        ),
        DockPosition::Right => (
            dock_rect.x - width + gap,
            anchor_gy - height / 2,
            [12.0, 0.0],
        ),
    };

    let min_x = monitor.x + margin;
    let max_x = (monitor.x + monitor.width - width - margin).max(min_x);
    let min_y = monitor.y + margin;
    let max_y = (monitor.y + monitor.height - height - margin).max(min_y);
    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);
    let local_anchor_x = ((anchor_gx - x) as f32 / scale).clamp(pad_dip, pad_dip + w_dip);
    let local_anchor_y = ((anchor_gy - y) as f32 / scale).clamp(pad_dip, pad_dip + h_dip);
    let origin_dip = match position {
        DockPosition::Bottom => [local_anchor_x, pad_dip + h_dip],
        DockPosition::Top => [local_anchor_x, pad_dip],
        DockPosition::Left => [pad_dip, local_anchor_y],
        DockPosition::Right => [pad_dip + w_dip, local_anchor_y],
    };
    FlyoutPlacement {
        x,
        y,
        width,
        height,
        origin_dip,
        slide_dip,
    }
}

pub(crate) struct FlyoutTransition {
    pub origin: OriginTransition,
    pub closing: bool,
    pub target_pos: [i32; 2],
    pub last_pos: [i32; 2],
    pub size_px: [i32; 2],
}

impl Default for FlyoutTransition {
    fn default() -> Self {
        Self {
            origin: OriginTransition::new([0.0, 0.0]),
            closing: false,
            target_pos: [0, 0],
            last_pos: [0, 0],
            size_px: [0, 0],
        }
    }
}

impl FlyoutTransition {
    pub fn start_open(&mut self, pl: &FlyoutPlacement) {
        self.closing = false;
        self.target_pos = [pl.x, pl.y];
        self.last_pos = [pl.x, pl.y];
        self.size_px = [pl.width, pl.height];
        self.origin = OriginTransition::new(pl.origin_dip)
            .with_slide(pl.slide_dip)
            .with_min_scale(0.88);
        self.origin.open();
    }

    pub fn start_close(&mut self) {
        self.closing = true;
        self.origin.close();
    }

    pub fn snap_open(&mut self, pl: &FlyoutPlacement) {
        self.closing = false;
        self.target_pos = [pl.x, pl.y];
        self.last_pos = [pl.x, pl.y];
        self.size_px = [pl.width, pl.height];
        self.origin = OriginTransition::new(pl.origin_dip)
            .with_slide(pl.slide_dip)
            .with_min_scale(0.88);
        self.origin.snap_open();
    }

    pub fn current_sample(&self) -> OriginTransitionSample {
        self.origin.sample()
    }

    pub fn step_and_apply(
        &mut self,
        _surf: &mut CompositionSurface,
        scale: f32,
        dt: f32,
        glass: &mut GlassUniforms,
    ) -> (bool, f32, bool) {
        let mut anim = self.origin.step(dt);
        let sample = self.origin.sample();
        let inv_scale = 1.0 / scale.max(0.5);
        let rect_dip = [
            glass.panel_origin[0] * inv_scale,
            glass.panel_origin[1] * inv_scale,
            glass.panel_size[0] * inv_scale,
            glass.panel_size[1] * inv_scale,
        ];
        let anim_dip = sample.transform_rect(rect_dip);
        glass.panel_origin = [anim_dip[0] * scale, anim_dip[1] * scale];
        glass.panel_size = [anim_dip[2] * scale, anim_dip[3] * scale];
        glass.corner_radius *= sample.scale;

        let t = sample.opacity;
        glass.tint_color[3] *= t;
        glass.specular_color[3] *= t;
        glass.accent_color[3] *= t;
        glass.blur_mix *= t;
        glass.refraction_strength *= t;
        glass.chromatic_strength *= t;
        glass.noise_dither *= t;

        let finished_closing = self.closing && self.origin.is_closed();
        if self.closing && !finished_closing {
            anim = true;
        }
        (anim, t, finished_closing)
    }
}

pub(crate) fn push_origin_transform(
    ctx: &ID2D1DeviceContext,
    sample: OriginTransitionSample,
) -> bool {
    if (sample.scale - 1.0).abs() < 0.001
        && sample.offset[0].abs() < 0.05
        && sample.offset[1].abs() < 0.05
    {
        return false;
    }
    let xform = Matrix3x2 {
        M11: sample.scale,
        M12: 0.0,
        M21: 0.0,
        M22: sample.scale,
        M31: sample.offset[0],
        M32: sample.offset[1],
    };
    unsafe {
        ctx.SetTransform(&xform);
    }
    true
}

pub(crate) fn pop_origin_transform(ctx: &ID2D1DeviceContext, pushed: bool) {
    if pushed {
        unsafe {
            ctx.SetTransform(&Matrix3x2::identity());
        }
    }
}

pub(crate) fn push_opacity_layer(ctx: &ID2D1DeviceContext, alpha: f32) -> bool {
    if alpha >= 0.995 {
        return false;
    }
    unsafe {
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: D2D_RECT_F {
                left: -4000.0,
                top: -4000.0,
                right: 4000.0,
                bottom: 4000.0,
            },
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: alpha.clamp(0.0, 1.0),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            ..Default::default()
        };
        ctx.PushLayer(&params, None);
    }
    true
}

pub(crate) fn pop_opacity_layer(ctx: &ID2D1DeviceContext, pushed: bool) {
    if pushed {
        unsafe {
            ctx.PopLayer();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_rounded_album_art(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    radius: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    album_bmp: Option<&ID2D1Bitmap1>,
    is_playing: bool,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect[0],
            top: rect[1],
            right: rect[0] + rect[2],
            bottom: rect[1] + rect[3],
        },
        radiusX: radius,
        radiusY: radius,
    };

    if let Some(bmp) = album_bmp {
        let drawn_clipped = unsafe {
            let sz = bmp.GetSize();
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
            };
            let sx = rect[2] / sz.width.max(1.0);
            let sy = rect[3] / sz.height.max(1.0);
            let brush_props = D2D1_BRUSH_PROPERTIES {
                opacity: 1.0,
                transform: Matrix3x2 {
                    M11: sx,
                    M12: 0.0,
                    M21: 0.0,
                    M22: sy,
                    M31: rect[0],
                    M32: rect[1],
                },
            };
            if let Ok(brush) = ctx.CreateBitmapBrush(bmp, Some(&props), Some(&brush_props)) {
                ctx.FillRoundedRectangle(&rr, &brush);
                true
            } else {
                false
            }
        };
        if !drawn_clipped {
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&rr.rect),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        }
        draw_glass_pill(ctx, rect, radius, [0.0; 4], hairline_color(tokens, 0.18), 0.8);
        return;
    }

    let bg = if is_playing {
        [accent[0], accent[1], accent[2], 0.22]
    } else {
        surface_fill(tokens, 0.10)
    };
    draw_glass_pill(ctx, rect, radius, bg, hairline_color(tokens, 0.18), 0.8);
    let note_pad = (rect[2].min(rect[3]) * 0.22).max(4.0);
    draw_music_icon(
        ctx,
        d2d_factory,
        [
            rect[0] + note_pad,
            rect[1] + note_pad,
            (rect[2] - note_pad * 2.0).max(8.0),
            (rect[3] - note_pad * 2.0).max(8.0),
        ],
        if is_playing {
            tokens.text_primary
        } else {
            tokens.text_secondary
        },
    );
}

fn draw_crescent_moon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    r: f32,
    color: [f32; 4],
) {
    unsafe {
        let outer = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: r,
            radiusY: r,
        };
        let cutout = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: cx + r * 0.44,
                y: cy - r * 0.30,
            },
            radiusX: r * 0.86,
            radiusY: r * 0.86,
        };
        if let (Ok(g_outer), Ok(g_cutout), Ok(path), Ok(brush)) = (
            d2d_factory.CreateEllipseGeometry(&outer),
            d2d_factory.CreateEllipseGeometry(&cutout),
            d2d_factory.CreatePathGeometry(),
            ctx.CreateSolidColorBrush(&d2d_color(color), None),
        ) {
            if let Ok(sink) = path.Open() {
                let res = g_outer.CombineWithGeometry(
                    &g_cutout,
                    D2D1_COMBINE_MODE_EXCLUDE,
                    None,
                    0.25,
                    &sink,
                );
                let _ = sink.Close();
                if res.is_ok() {
                    ctx.FillGeometry(&path, &brush, None);
                    return;
                }
            }
        }
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
            ctx.FillEllipse(&outer, &brush);
        }
    }
}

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
    let moon_col = [0.88, 0.93, 1.0, 0.95];
    let star_col = [0.95, 0.97, 1.0, 0.88];
    let cloud_col = [text_pri[0], text_pri[1], text_pri[2], 0.90];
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
                    draw_crescent_moon(ctx, d2d_factory, cx - sz * 0.04, cy + sz * 0.02, sz * 0.30, moon_col);
                    draw_glass_pill(
                        ctx,
                        [cx + sz * 0.20, cy - sz * 0.30, sz * 0.10, sz * 0.10],
                        sz * 0.05,
                        star_col,
                        [0.0; 4],
                        0.0,
                    );
                    draw_glass_pill(
                        ctx,
                        [cx + sz * 0.30, cy - sz * 0.08, sz * 0.07, sz * 0.07],
                        sz * 0.035,
                        star_col,
                        [0.0; 4],
                        0.0,
                    );
                }
            }
            WeatherCondition::PartlyCloudy => {
                if is_day {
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
                } else {
                    draw_crescent_moon(
                        ctx,
                        d2d_factory,
                        cx - sz * 0.16,
                        cy - sz * 0.15,
                        sz * 0.21,
                        moon_col,
                    );
                    draw_glass_pill(
                        ctx,
                        [cx + sz * 0.18, cy - sz * 0.32, sz * 0.08, sz * 0.08],
                        sz * 0.04,
                        star_col,
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_cloud_shape(ctx, cx + sz * 0.06, cy + sz * 0.12, sz * 0.72, cloud_col);
            }
            WeatherCondition::Cloudy | WeatherCondition::Fog => {
                if !is_day {
                    draw_crescent_moon(
                        ctx,
                        d2d_factory,
                        cx - sz * 0.18,
                        cy - sz * 0.16,
                        sz * 0.19,
                        [moon_col[0], moon_col[1], moon_col[2], 0.78],
                    );
                    draw_cloud_shape(ctx, cx + sz * 0.04, cy + sz * 0.08, sz * 0.74, cloud_col);
                } else {
                    draw_cloud_shape(ctx, cx, cy, sz * 0.82, cloud_col);
                }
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
        draw_glass_pill(ctx, rect, 10.0, fill, [0.0; 4], 0.0);
    }
    draw_weather_icon(
        ctx,
        d2d_factory,
        [rect[0] + (rect[2] - 16.0) * 0.5, rect[1], 16.0, 16.0],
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
        9.4,
        600,
        tokens.text_primary,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryPillMode {
    Full,
    HidePercentages,
    CompactSummary,
}

#[inline]
fn battery_pct_label_width(pct: u8) -> f32 {
    if pct >= 100 {
        31.0
    } else if pct >= 10 {
        24.5
    } else {
        19.0
    }
}

pub fn battery_widget_has_content(cfg: &MiniGlassConfig, battery: &BatterySnapshot) -> bool {
    if !cfg.battery.enabled {
        return false;
    }
    let visible = cfg.battery.visible_sorted_devices(&battery.devices);
    !(visible.is_empty() && cfg.battery.hide_when_empty)
}

fn measure_full_battery_pill_width(
    visible: &[&DeviceBattery],
    show_pct: bool,
) -> f32 {
    if visible.is_empty() {
        return 34.0;
    }
    let mut w = 10.0_f32;
    for (idx, dev) in visible.iter().enumerate() {
        if idx > 0 {
            w += 9.0; // gap + hairline + gap
        }
        w += 15.0 + 3.0 + 20.0;
        if dev.is_charging {
            w += 2.0 + 9.0;
        }
        if show_pct {
            w += 2.0 + battery_pct_label_width(dev.percentage);
        }
    }
    w + 10.0
}

pub fn resolve_battery_dock_layout(
    cfg: &MiniGlassConfig,
    battery: &BatterySnapshot,
    max_width_dip: f32,
) -> (f32, BatteryPillMode) {
    if !battery_widget_has_content(cfg, battery) {
        return (0.0, BatteryPillMode::CompactSummary);
    }
    let visible = cfg.battery.visible_sorted_devices(&battery.devices);
    if visible.is_empty() {
        return (34.0, BatteryPillMode::CompactSummary);
    }
    let full_w = measure_full_battery_pill_width(&visible, cfg.battery.show_percentage_text);
    if !cfg.battery.auto_compact_when_crowded
        || (visible.len() <= 3 && full_w <= max_width_dip)
    {
        return (full_w, BatteryPillMode::Full);
    }
    if cfg.battery.show_percentage_text {
        let no_pct_w = measure_full_battery_pill_width(&visible, false);
        if visible.len() <= 4 && no_pct_w <= max_width_dip {
            return (no_pct_w, BatteryPillMode::HidePercentages);
        }
    }
    let summary_w = if visible.len() > 1 { 74.0 } else { 58.0 };
    (summary_w, BatteryPillMode::CompactSummary)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_battery_pill_h(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    cfg: &MiniGlassConfig,
    battery: &BatterySnapshot,
    mode: BatteryPillMode,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_weight: f32,
    pulse_alpha: f32,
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

    let visible = cfg.battery.visible_sorted_devices(&battery.devices);
    if visible.is_empty() {
        draw_battery_meter(
            ctx,
            d2d_factory,
            [
                rect[0] + (rect[2] - 20.0) * 0.5,
                rect[1] + (rect[3] - 11.0) * 0.5,
                20.0,
                11.0,
            ],
            0,
            false,
            true,
            cfg.battery.low_battery_threshold,
            cfg.battery.critical_battery_threshold,
            tokens,
            accent,
            0.0,
        );
        return;
    }

    let cy = rect[1] + rect[3] * 0.5;
    let div_col = hairline_color(tokens, 0.17);

    if mode == BatteryPillMode::CompactSummary {
        let primary = visible
            .iter()
            .copied()
            .min_by_key(|d| d.percentage)
            .unwrap_or(visible[0]);
        let (low_th, crit_th) = cfg.battery.get_device_thresholds(&primary.id);
        let status_col = battery_status_color(
            primary.percentage,
            primary.is_charging,
            primary.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse_alpha,
        );
        let icon_col = if primary.is_asleep && !primary.is_charging {
            [tokens.text_secondary[0], tokens.text_secondary[1], tokens.text_secondary[2], 0.65]
        } else {
            tokens.text_primary
        };
        let mut x = rect[0] + 6.0;
        draw_peripheral_icon(ctx, d2d_factory, [x, cy - 7.5, 15.0, 15.0], primary.device_type, icon_col);
        x += 17.0;
        let lbl = if visible.len() > 1 {
            format!("{}% +{}", primary.percentage, visible.len() - 1)
        } else {
            format!("{}%", primary.percentage)
        };
        let lbl_col = if primary.percentage <= crit_th && !primary.is_charging {
            status_col
        } else {
            tokens.text_primary
        };
        draw_text_centered(
            ctx,
            dwrite,
            &lbl,
            [x, rect[1], (rect[0] + rect[2] - x - 4.0).max(20.0), rect[3]],
            10.2,
            600,
            lbl_col,
        );
        return;
    }

    let show_pct = mode == BatteryPillMode::Full && cfg.battery.show_percentage_text;
    let mut x = rect[0] + 10.0;
    for (idx, dev) in visible.iter().enumerate() {
        if idx > 0 {
            x += 4.0;
            draw_hairline_v(ctx, x, cy - 7.5, 15.0, div_col);
            x += 5.0;
        }
        let (low_th, crit_th) = cfg.battery.get_device_thresholds(&dev.id);
        let status_col = battery_status_color(
            dev.percentage,
            dev.is_charging,
            dev.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse_alpha,
        );
        let icon_col = if dev.is_asleep && !dev.is_charging {
            [tokens.text_secondary[0], tokens.text_secondary[1], tokens.text_secondary[2], 0.60]
        } else {
            tokens.text_primary
        };

        draw_peripheral_icon(ctx, d2d_factory, [x, cy - 7.5, 15.0, 15.0], dev.device_type, icon_col);
        x += 18.0;

        draw_battery_meter(
            ctx,
            d2d_factory,
            [x, cy - 5.5, 20.0, 11.0],
            dev.percentage,
            dev.is_charging,
            dev.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse_alpha,
        );
        x += 20.0;

        if dev.is_charging {
            x += 2.0;
            draw_charging_bolt_icon(ctx, d2d_factory, [x, cy - 5.5, 9.0, 11.0], status_col);
            x += 9.0;
        }

        if show_pct {
            x += 2.0;
            let pct_w = battery_pct_label_width(dev.percentage);
            let txt = if dev.is_asleep && !dev.is_charging {
                "Zzz".to_string()
            } else {
                format!("{}%", dev.percentage)
            };
            let txt_col = if dev.is_asleep && !dev.is_charging {
                tokens.text_secondary
            } else if dev.percentage <= crit_th && !dev.is_charging {
                status_col
            } else {
                tokens.text_primary
            };
            draw_text_centered(ctx, dwrite, &txt, [x, rect[1], pct_w, rect[3]], 10.4, 600, txt_col);
            x += pct_w;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_battery_pill_v(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    cfg: &MiniGlassConfig,
    battery: &BatterySnapshot,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_weight: f32,
    pulse_alpha: f32,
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

    let visible = cfg.battery.visible_sorted_devices(&battery.devices);
    let cx = rect[0] + rect[2] * 0.5;
    if visible.is_empty() {
        draw_battery_meter(
            ctx,
            d2d_factory,
            [cx - 9.0, rect[1] + 10.0, 18.0, 10.0],
            0,
            false,
            true,
            cfg.battery.low_battery_threshold,
            cfg.battery.critical_battery_threshold,
            tokens,
            accent,
            0.0,
        );
        return;
    }

    let primary = visible
        .iter()
        .copied()
        .min_by_key(|d| d.percentage)
        .unwrap_or(visible[0]);
    let (low_th, crit_th) = cfg.battery.get_device_thresholds(&primary.id);
    let status_col = battery_status_color(
        primary.percentage,
        primary.is_charging,
        primary.is_asleep,
        low_th,
        crit_th,
        tokens,
        accent,
        pulse_alpha,
    );

    draw_peripheral_icon(
        ctx,
        d2d_factory,
        [cx - 7.5, rect[1] + 2.0, 15.0, 15.0],
        primary.device_type,
        tokens.text_primary,
    );
    let lbl = if visible.len() > 1 {
        format!("{}%·{}", primary.percentage, visible.len())
    } else {
        format!("{}%", primary.percentage)
    };
    let txt_col = if primary.percentage <= crit_th && !primary.is_charging {
        status_col
    } else {
        tokens.text_primary
    };
    draw_text_centered(
        ctx,
        dwrite,
        &lbl,
        [rect[0], rect[1] + 18.0, rect[2], 14.0],
        8.8,
        600,
        txt_col,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::{BatteryDeviceConfig, BatterySource, DeviceType};

    #[test]
    fn battery_dock_layout_hides_when_empty_and_compacts_when_crowded() {
        let mut cfg = MiniGlassConfig::default();
        let mut snap = BatterySnapshot::default();
        assert!(!battery_widget_has_content(&cfg, &snap));
        assert_eq!(resolve_battery_dock_layout(&cfg, &snap, 260.0).0, 0.0);

        cfg.battery.hide_when_empty = false;
        assert!(battery_widget_has_content(&cfg, &snap));
        assert_eq!(resolve_battery_dock_layout(&cfg, &snap, 260.0).0, 34.0);

        cfg.battery.hide_when_empty = true;
        for i in 0..2 {
            snap.devices.push(DeviceBattery::new(
                format!("d{i}"),
                format!("Mouse {i}"),
                DeviceType::Mouse,
                80,
                false,
                true,
                BatterySource::LogitechHidpp,
            ));
        }
        let (w2, m2) = resolve_battery_dock_layout(&cfg, &snap, 320.0);
        assert_eq!(m2, BatteryPillMode::Full);
        assert!(w2 > 100.0);

        // Constrained width forces compact mode
        let (w_compact, m_compact) = resolve_battery_dock_layout(&cfg, &snap, 85.0);
        assert_eq!(m_compact, BatteryPillMode::CompactSummary);
        assert_eq!(w_compact, 74.0);

        // Hiding all devices hides pill again when hide_when_empty = true
        for i in 0..2 {
            cfg.battery.device_configs.insert(
                format!("d{i}"),
                BatteryDeviceConfig {
                    hidden: true,
                    ..Default::default()
                },
            );
        }
        assert!(!battery_widget_has_content(&cfg, &snap));
        assert_eq!(resolve_battery_dock_layout(&cfg, &snap, 320.0).0, 0.0);
    }

    #[test]
    fn compute_flyout_placement_clamps_safely_on_small_high_dpi_portrait_monitors() {
        let mon = MonitorInfo {
            id: "SMALL".into(),
            is_primary: true,
            x: 100,
            y: 50,
            width: 600,
            height: 700,
            work_x: 100,
            work_y: 50,
            work_width: 600,
            work_height: 620,
            dpi_x: 192,
            dpi_y: 192,
            scale_factor: 2.0,
            refresh_hz: 60,
            is_portrait: true,
            hmonitor_raw: 0,
        };
        let dock_rect = DockRect {
            x: 100,
            y: 670,
            width: 600,
            height: 80,
        };
        let pl = compute_flyout_placement(&mon, DockPosition::Bottom, dock_rect, 150.0, 0.0, 348.0, 384.0, 10.0);
        let margin = (8.0 * mon.scale_factor).round() as i32;
        assert!(pl.width <= mon.width - margin * 2);
        assert!(pl.height <= mon.height - margin * 2);
        assert!(pl.x >= mon.x + margin);
        assert!(pl.y >= mon.y + margin);
        assert!(pl.x + pl.width <= mon.x + mon.width - margin);
        assert!(pl.y + pl.height <= mon.y + mon.height - margin);
    }
}
