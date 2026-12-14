use std::f32::consts::{FRAC_PI_2, TAU};
use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1LinearGradientBrush, ID2D1RenderTarget,
    ID2D1StrokeStyle1, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINE_JOIN_ROUND,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_STROKE_STYLE_PROPERTIES1,
    D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_EXTRA_LIGHT, DWRITE_FONT_WEIGHT_LIGHT, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};

use miniglass_core::config::ScreensaverStyle;
use miniglass_core::{MediaSnapshot, MiniGlassConfig, ThemeId, ThemeTokens};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    d2d_color, draw_glass_pill, draw_music_icon, draw_progress_bar, draw_text, GlassUniforms,
};

const NOW_PLAYING_W: f32 = 368.0;
const NOW_PLAYING_H: f32 = 62.0;
const CLOCK_RING_RADIUS: f32 = 128.0;

pub fn cap_oled_color(rgb: [f32; 3], max_brightness: f32, alpha: f32) -> [f32; 4] {
    let b = max_brightness.clamp(0.15, 1.0);
    [
        (rgb[0] * b).clamp(0.0, 1.0),
        (rgb[1] * b).clamp(0.0, 1.0),
        (rgb[2] * b).clamp(0.0, 1.0),
        alpha.clamp(0.0, 1.0),
    ]
}

pub fn has_media_pill(cfg: &MiniGlassConfig, media: &MediaSnapshot) -> bool {
    cfg.screensaver.show_media && media.active && !media.title.is_empty()
}

fn now_playing_rect_dip(
    dip_w: f32,
    dip_h: f32,
    cfg: &MiniGlassConfig,
    orbit: [f32; 2],
) -> [f32; 4] {
    let cx = dip_w * 0.5 + orbit[0];
    let cy = dip_h * 0.5 + orbit[1];
    let y = if cfg.screensaver.show_clock {
        cy + CLOCK_RING_RADIUS + 34.0
    } else {
        cy - NOW_PLAYING_H * 0.5
    };
    [cx - NOW_PLAYING_W * 0.5, y, NOW_PLAYING_W, NOW_PLAYING_H]
}

#[allow(clippy::too_many_arguments)]
pub fn make_screensaver_panels(
    sw: f32,
    sh: f32,
    scale: f32,
    cfg: &MiniGlassConfig,
    accent: [f32; 4],
    media: &MediaSnapshot,
    orbit: [f32; 2],
    time_sec: f32,
    progress: f32,
    eased: f32,
) -> Vec<GlassUniforms> {
    let oled_tokens = ThemeTokens::from_preset(ThemeId::OledPure);
    let bright = cfg.screensaver.max_brightness.clamp(0.15, 1.0);

    // Silky cinematic dim + blur dissolve:
    // Early phase (0.0 -> 0.35) brings in the blurred desktop veil;
    // Mid-to-late phase (0.20 -> 1.0) dims cleanly to pure #000000 true OLED black.
    let blur_veil = (progress / 0.32).clamp(0.0, 1.0);
    let black_mix = smoothstep_scalar(0.14, 0.98, progress);

    let mut bg_dissolve = make_glass_uniforms_from_theme(
        &oled_tokens,
        [0.0; 4],
        sw,
        sh,
        [0.0, 0.0, sw, sh],
        0.0,
        time_sec,
        0.0,
        [sw * 0.5, sh * 0.5],
    );
    bg_dissolve.tint_color = [0.0, 0.0, 0.0, black_mix];
    bg_dissolve.specular_color = [0.0; 4];
    bg_dissolve.refraction_strength = 0.0;
    bg_dissolve.chromatic_strength = 0.0;
    bg_dissolve.noise_dither = if black_mix >= 0.999 { 0.0 } else { 1.0 / 255.0 };
    bg_dissolve.blur_mix = blur_veil / 0.86;

    let mut panels = Vec::with_capacity(2);
    panels.push(bg_dissolve);

    if has_media_pill(cfg, media) {
        let dip_w = sw / scale.max(0.5);
        let dip_h = sh / scale.max(0.5);
        let pill_dip = now_playing_rect_dip(dip_w, dip_h, cfg, orbit);
        let px_rect = [
            pill_dip[0] * scale,
            pill_dip[1] * scale,
            pill_dip[2] * scale,
            pill_dip[3] * scale,
        ];
        let ui_alpha = smoothstep_scalar(0.28, 1.0, eased);
        let mut pill_glass = make_glass_uniforms_from_theme(
            &oled_tokens,
            cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.32 * ui_alpha),
            sw,
            sh,
            px_rect,
            18.0 * scale,
            time_sec,
            0.0,
            [px_rect[0] + px_rect[2] * 0.5, px_rect[1] + px_rect[3] * 0.5],
        );
        pill_glass.tint_color = [0.012 * bright, 0.014 * bright, 0.020 * bright, 0.88 * ui_alpha];
        pill_glass.specular_color =
            cap_oled_color([0.74, 0.82, 0.94], bright, 0.22 * ui_alpha);
        pill_glass.refraction_strength = 0.22 * (1.0 - eased * 0.65);
        pill_glass.chromatic_strength = 0.06;
        panels.push(pill_glass);
    }

    panels
}

#[allow(clippy::too_many_arguments)]
pub fn draw_screensaver_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cfg: &MiniGlassConfig,
    accent: [f32; 4],
    media: &MediaSnapshot,
    audio_spectrum: &[f32; 16],
    orbit: [f32; 2],
    time_sec: f32,
    seconds_frac: f32,
    eased: f32,
    clock_str: &str,
    date_str: &str,
) {
    let ui_alpha = smoothstep_scalar(0.25, 1.0, eased);
    if ui_alpha <= 0.005 {
        return;
    }

    let bright = cfg.screensaver.max_brightness.clamp(0.15, 1.0);
    let cx = dip_w * 0.5 + orbit[0];
    let cy = dip_h * 0.5 + orbit[1] - if has_media_pill(cfg, media) { 26.0 } else { 0.0 };

    // 1. Background style ambient artwork (strictly OLED-safe, fading to #000000 away from center)
    match cfg.screensaver.style {
        ScreensaverStyle::LiquidAurora => {
            draw_liquid_aurora(
                ctx,
                d2d_factory,
                dip_w,
                dip_h,
                cx,
                cy,
                accent,
                bright,
                ui_alpha,
                time_sec,
                media.is_playing,
            );
        }
        ScreensaverStyle::CosmicOrbit => {
            draw_cosmic_orbit(
                ctx,
                d2d_factory,
                dip_w,
                dip_h,
                cx,
                cy,
                orbit,
                accent,
                bright,
                ui_alpha,
                time_sec,
            );
        }
        ScreensaverStyle::BreathingHalo => {
            draw_breathing_halo(
                ctx,
                d2d_factory,
                cx,
                cy,
                accent,
                bright,
                ui_alpha,
                time_sec,
                media.is_playing,
            );
        }
    }

    // 2. Editorial ultra-light clock + animated seconds arc + subtle date line
    if cfg.screensaver.show_clock {
        if cfg.screensaver.show_seconds_arc {
            draw_seconds_arc(
                ctx,
                d2d_factory,
                cx,
                cy,
                CLOCK_RING_RADIUS,
                seconds_frac,
                accent,
                bright,
                ui_alpha,
            );
        }

        let clock_rect = [cx - 170.0, cy - 48.0, 340.0, 74.0];
        draw_editorial_clock(
            ctx,
            dwrite,
            clock_str,
            clock_rect,
            64.0,
            cap_oled_color([0.96, 0.97, 1.0], bright, 0.94 * ui_alpha),
        );

        if cfg.screensaver.show_date && !date_str.is_empty() {
            let date_rect = [cx - 140.0, cy + 28.0, 280.0, 24.0];
            draw_editorial_subtitle(
                ctx,
                dwrite,
                &date_str.to_uppercase(),
                date_rect,
                12.5,
                cap_oled_color(
                    [
                        0.45 + accent[0] * 0.55,
                        0.48 + accent[1] * 0.52,
                        0.56 + accent[2] * 0.44,
                    ],
                    bright,
                    0.82 * ui_alpha,
                ),
            );
        }
    }

    // 3. Sleek floating Now Playing glass pill with gentle animated or live spectrum audio bars
    if has_media_pill(cfg, media) {
        let pill = now_playing_rect_dip(dip_w, dip_h, cfg, orbit);
        draw_now_playing_pill(
            ctx,
            dwrite,
            d2d_factory,
            pill,
            accent,
            media,
            audio_spectrum,
            bright,
            ui_alpha,
            time_sec,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_liquid_aurora(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cx: f32,
    cy: f32,
    accent: [f32; 4],
    bright: f32,
    alpha: f32,
    time_sec: f32,
    media_playing: bool,
) {
    let span = (dip_w * 0.72).min(960.0);
    let x0 = cx - span * 0.5;
    let x1 = cx + span * 0.5;
    let reactivity = if media_playing { 1.32 } else { 1.0 };

    // Complementary iridescent aurora palette derived from adaptive accent
    let irid_a = [
        (accent[0] * 0.65 + 0.14).min(1.0),
        (accent[1] * 0.90 + 0.18).min(1.0),
        (accent[2] * 1.05 + 0.20).min(1.0),
    ];
    let irid_b = [
        (accent[0] * 0.95 + 0.24).min(1.0),
        (accent[1] * 0.52 + 0.16).min(1.0),
        (accent[2] * 0.96 + 0.22).min(1.0),
    ];

    let ribbons = [
        (-28.0, 42.0 * reactivity, 0.42, 0.0, irid_a, 14.0, 2.0, 0.36),
        (8.0, 34.0 * reactivity, 0.53, 1.8, irid_b, 11.0, 1.6, 0.30),
        (36.0, 26.0 * reactivity, 0.35, 3.3, [0.55, 0.84, 1.0], 9.0, 1.3, 0.26),
    ];

    unsafe {
        let Some(stroke) = create_round_stroke(d2d_factory) else {
            return;
        };

        for (y_off, amp, freq, phase, col, bloom_w, core_w, base_op) in ribbons {
            let p0 = D2D_POINT_2F {
                x: x0,
                y: cy + y_off + (time_sec * freq + phase).sin() * amp * 0.35,
            };
            let c1 = D2D_POINT_2F {
                x: x0 + span * 0.33,
                y: cy + y_off - (time_sec * freq * 1.15 + phase + 0.9).sin() * amp,
            };
            let c2 = D2D_POINT_2F {
                x: x0 + span * 0.67,
                y: cy + y_off + (time_sec * freq * 0.92 + phase + 2.1).cos() * amp,
            };
            let p1 = D2D_POINT_2F {
                x: x1,
                y: cy + y_off - (time_sec * freq + phase + 1.4).sin() * amp * 0.35,
            };

            let Ok(geom) = d2d_factory.CreatePathGeometry() else {
                continue;
            };
            if let Ok(sink) = geom.Open() {
                sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: c1,
                    point2: c2,
                    point3: p1,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
            }

            if let Some(bloom_brush) = create_horizontal_fade_brush(
                ctx,
                x0,
                x1,
                cy + y_off,
                cap_oled_color(col, bright, base_op * 0.34 * alpha),
            ) {
                ctx.DrawGeometry(&geom, &bloom_brush, bloom_w, &stroke);
            }
            if let Some(core_brush) = create_horizontal_fade_brush(
                ctx,
                x0,
                x1,
                cy + y_off,
                cap_oled_color(
                    [
                        (col[0] + 0.25).min(1.0),
                        (col[1] + 0.25).min(1.0),
                        (col[2] + 0.25).min(1.0),
                    ],
                    bright,
                    base_op * 0.85 * alpha,
                ),
            ) {
                ctx.DrawGeometry(&geom, &core_brush, core_w, &stroke);
            }
        }

        // Delicate drifting motes confined near the central composition (OLED-safe)
        let mote_count = 16usize;
        let field_h = (dip_h * 0.42).min(340.0);
        for i in 0..mote_count {
            let fi = i as f32;
            let h1 = hash11(fi * 17.3 + 1.9);
            let h2 = hash11(fi * 31.7 + 4.2);
            let h3 = hash11(fi * 53.1 + 8.7);
            let drift_x = ((h1 + time_sec * (0.012 + h3 * 0.015)) % 1.0) * 2.0 - 1.0;
            let mx = cx + drift_x * (span * 0.44);
            let my = cy + (h2 - 0.5) * field_h + (time_sec * (0.4 + h3 * 0.6) + fi).sin() * 14.0;
            let edge_fade = (1.0 - drift_x.abs()).clamp(0.0, 1.0);
            let pulse = 0.45 + 0.55 * (time_sec * (0.7 + h2) + fi * 1.7).sin();
            let rad = 1.2 + h3 * 2.0;
            let mote_col = if i % 2 == 0 { irid_a } else { irid_b };
            let c_halo = cap_oled_color(mote_col, bright, 0.14 * edge_fade * pulse * alpha);
            let c_core = cap_oled_color([0.92, 0.96, 1.0], bright, 0.42 * edge_fade * pulse * alpha);

            if let Ok(b_halo) = ctx.CreateSolidColorBrush(&d2d_color(c_halo), None) {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: mx, y: my },
                        radiusX: rad * 2.6,
                        radiusY: rad * 2.6,
                    },
                    &b_halo,
                );
            }
            if let Ok(b_core) = ctx.CreateSolidColorBrush(&d2d_color(c_core), None) {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: mx, y: my },
                        radiusX: rad,
                        radiusY: rad,
                    },
                    &b_core,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cosmic_orbit(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cx: f32,
    cy: f32,
    orbit: [f32; 2],
    accent: [f32; 4],
    bright: f32,
    alpha: f32,
    time_sec: f32,
) {
    unsafe {
        let Some(stroke) = create_round_stroke(d2d_factory) else {
            return;
        };

        // Deep-space OLED bokeh starfield with subtle parallax drift
        let field_w = (dip_w * 0.78).min(1120.0);
        let field_h = (dip_h * 0.72).min(680.0);
        for i in 0..42usize {
            let fi = i as f32;
            let hx = hash11(fi * 13.7 + 2.1) - 0.5;
            let hy = hash11(fi * 29.3 + 5.7) - 0.5;
            let depth = 0.3 + 0.7 * hash11(fi * 41.9 + 1.3);
            let sx = cx + hx * field_w - orbit[0] * (0.35 * depth);
            let sy = cy + hy * field_h - orbit[1] * (0.35 * depth);

            // Fade smoothly toward outer screen bounds to preserve pure black borders
            let radial = ((hx * 2.0).powi(2) + (hy * 2.0).powi(2)).sqrt();
            let radial_fade = (1.0 - smoothstep_scalar(0.55, 1.05, radial)).max(0.0);
            let twinkle = 0.45 + 0.55 * (time_sec * (0.6 + depth * 0.9) + fi * 2.3).sin();

            let is_bokeh = i % 6 == 0;
            let r = if is_bokeh {
                2.6 + depth * 2.4
            } else {
                0.8 + depth * 1.1
            };
            let star_rgb = if i % 4 == 0 {
                [accent[0], accent[1], accent[2]]
            } else {
                [0.82, 0.89, 1.0]
            };
            let op = (if is_bokeh { 0.16 } else { 0.44 }) * radial_fade * twinkle * alpha;
            if op <= 0.004 {
                continue;
            }
            if let Ok(brush) =
                ctx.CreateSolidColorBrush(&d2d_color(cap_oled_color(star_rgb, bright, op)), None)
            {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: sx, y: sy },
                        radiusX: r,
                        radiusY: r,
                    },
                    &brush,
                );
            }
        }

        // Thin geometric orbital rings + orbiting satellite nodes
        let rings = [
            (164.0, 164.0, 0.14, 0.10, [0.76, 0.84, 0.96], 0.14),
            (226.0, 148.0, -0.09, 0.22, [accent[0], accent[1], accent[2]], 0.19),
            (278.0, 278.0, 0.06, 0.40, [0.66, 0.76, 0.92], 0.09),
        ];

        for (idx, (rx, ry, speed, tilt, col, ring_op)) in rings.into_iter().enumerate() {
            let ox = cx + (time_sec * 0.12 + idx as f32).sin() * 4.0;
            let oy = cy + (time_sec * 0.09 + idx as f32 * 1.7).cos() * 3.0;
            if let Ok(ring_brush) = ctx.CreateSolidColorBrush(
                &d2d_color(cap_oled_color(col, bright, ring_op * alpha)),
                None,
            ) {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: ox, y: oy },
                        radiusX: rx,
                        radiusY: ry,
                    },
                    &ring_brush,
                    0.95,
                    &stroke,
                );
            }

            let ang = time_sec * speed + idx as f32 * 2.1 + tilt;
            let sat_x = ox + rx * ang.cos();
            let sat_y = oy + ry * ang.sin();
            if let Ok(halo_brush) = ctx.CreateSolidColorBrush(
                &d2d_color(cap_oled_color(col, bright, 0.22 * alpha)),
                None,
            ) {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: sat_x, y: sat_y },
                        radiusX: 5.5,
                        radiusY: 5.5,
                    },
                    &halo_brush,
                );
            }
            if let Ok(node_brush) = ctx.CreateSolidColorBrush(
                &d2d_color(cap_oled_color([0.94, 0.97, 1.0], bright, 0.72 * alpha)),
                None,
            ) {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: sat_x, y: sat_y },
                        radiusX: 2.1,
                        radiusY: 2.1,
                    },
                    &node_brush,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_breathing_halo(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    accent: [f32; 4],
    bright: f32,
    alpha: f32,
    time_sec: f32,
    media_playing: bool,
) {
    let breath_speed = if media_playing { 0.95 } else { 0.62 };
    let breath = (time_sec * breath_speed).sin();
    let base_r = CLOCK_RING_RADIUS + 30.0 + breath * 8.5;
    let drift_x = cx + (time_sec * 0.28).cos() * 4.0;
    let drift_y = cy + (time_sec * 0.22 + 0.7).sin() * 3.5;

    unsafe {
        let Some(stroke) = create_round_stroke(d2d_factory) else {
            return;
        };

        // Soft diffused caustic ring layers
        let layers = [
            (base_r + 12.0, 22.0, [accent[0], accent[1], accent[2]], 0.055),
            (base_r + 3.0, 8.0, [accent[0], accent[1], accent[2]], 0.14),
            (base_r, 1.8, [0.82, 0.91, 1.0], 0.34),
            (base_r - 14.0, 1.0, [accent[0], accent[1], accent[2]], 0.12),
        ];

        for (r, width, col, op) in layers {
            if let Ok(brush) = ctx.CreateSolidColorBrush(
                &d2d_color(cap_oled_color(col, bright, op * alpha)),
                None,
            ) {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: drift_x, y: drift_y },
                        radiusX: r,
                        radiusY: r,
                    },
                    &brush,
                    width,
                    &stroke,
                );
            }
        }

        // Orbiting specular caustic arc segment along the refractive halo
        let arc_start = time_sec * 0.34;
        let arc_span = 1.45 + 0.25 * breath;
        draw_arc_segment(
            ctx,
            d2d_factory,
            drift_x,
            drift_y,
            base_r,
            arc_start,
            arc_start + arc_span,
            2.6,
            cap_oled_color([0.94, 0.97, 1.0], bright, 0.54 * alpha),
            &stroke,
        );
        draw_arc_segment(
            ctx,
            d2d_factory,
            drift_x,
            drift_y,
            base_r,
            arc_start + std::f32::consts::PI,
            arc_start + std::f32::consts::PI + arc_span * 0.75,
            2.0,
            cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.42 * alpha),
            &stroke,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_seconds_arc(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    radius: f32,
    seconds_frac: f32,
    accent: [f32; 4],
    bright: f32,
    alpha: f32,
) {
    unsafe {
        let Some(stroke) = create_round_stroke(d2d_factory) else {
            return;
        };

        // Faint hairline track
        if let Ok(track_brush) = ctx.CreateSolidColorBrush(
            &d2d_color(cap_oled_color([0.85, 0.90, 0.98], bright, 0.08 * alpha)),
            None,
        ) {
            ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &track_brush,
                1.25,
                &stroke,
            );
        }

        let frac = seconds_frac.clamp(0.015, 0.998);
        let start_ang = -FRAC_PI_2;
        let end_ang = start_ang + frac * TAU;

        draw_arc_segment(
            ctx,
            d2d_factory,
            cx,
            cy,
            radius,
            start_ang,
            end_ang,
            2.1,
            cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.84 * alpha),
            &stroke,
        );

        // Luminous leading dot at current second position
        let tip_x = cx + radius * end_ang.cos();
        let tip_y = cy + radius * end_ang.sin();
        if let Ok(glow_brush) = ctx.CreateSolidColorBrush(
            &d2d_color(cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.28 * alpha)),
            None,
        ) {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: tip_x, y: tip_y },
                    radiusX: 5.5,
                    radiusY: 5.5,
                },
                &glow_brush,
            );
        }
        if let Ok(dot_brush) = ctx.CreateSolidColorBrush(
            &d2d_color(cap_oled_color([0.98, 0.99, 1.0], bright, 0.92 * alpha)),
            None,
        ) {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: tip_x, y: tip_y },
                    radiusX: 2.3,
                    radiusY: 2.3,
                },
                &dot_brush,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_now_playing_pill(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    pill: [f32; 4],
    accent: [f32; 4],
    media: &MediaSnapshot,
    audio_spectrum: &[f32; 16],
    bright: f32,
    alpha: f32,
    time_sec: f32,
) {
    // Low-luminance glass hairline around floating Now Playing pill
    draw_glass_pill(
        ctx,
        pill,
        18.0,
        [0.0; 4],
        cap_oled_color([0.85, 0.90, 0.98], bright, 0.14 * alpha),
        0.9,
    );

    let badge = [pill[0] + 12.0, pill[1] + 12.0, 34.0, 34.0];
    draw_glass_pill(
        ctx,
        badge,
        10.0,
        cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.18 * alpha),
        cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.32 * alpha),
        0.8,
    );
    draw_music_icon(
        ctx,
        d2d_factory,
        [badge[0] + 6.0, badge[1] + 6.0, 22.0, 22.0],
        cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.94 * alpha),
    );

    // Live 16-band OLED-safe audio spectrum bars (or gentle 4-bar fallback when idle/silent)
    let has_live_spectrum = media.is_playing && audio_spectrum.iter().any(|&v| v > 0.01);
    let bars_w = if has_live_spectrum { 56.0 } else { 26.0 };
    let bars_x = pill[0] + pill[2] - bars_w - 14.0;
    let bars_base_y = pill[1] + pill[3] * 0.5 + 8.0;

    if has_live_spectrum {
        let bar_w = 2.2;
        let bar_gap = 1.35;
        let max_h = 18.0;
        for (i, &band) in audio_spectrum.iter().enumerate() {
            let level = band.clamp(0.0, 1.0).powf(0.84);
            let bh = (2.5 + level * (max_h - 2.5)).clamp(2.5, max_h);
            let bx = bars_x + i as f32 * (bar_w + bar_gap);
            let freq_t = i as f32 / 15.0;
            let bar_rgb = [
                (0.28 + accent[0] * 0.72 + 0.16 * freq_t).min(1.0),
                (0.38 + accent[1] * 0.62 + 0.12 * freq_t).min(1.0),
                (0.52 + accent[2] * 0.48 + 0.14 * freq_t).min(1.0),
            ];
            draw_glass_pill(
                ctx,
                [bx, bars_base_y - bh, bar_w, bh],
                bar_w * 0.5,
                cap_oled_color(bar_rgb, bright, (0.48 + 0.42 * level) * alpha),
                [0.0; 4],
                0.0,
            );
        }
    } else {
        let bar_w = 2.6;
        let bar_gap = 2.8;
        for b in 0..4usize {
            let fb = b as f32;
            let h_norm = if media.is_playing {
                0.28 + 0.72 * (0.5 + 0.5 * (time_sec * (3.2 + fb * 0.85) + fb * 1.4).sin())
            } else {
                0.22 + 0.08 * (fb % 2.0)
            };
            let bh = 3.5 + h_norm * 13.0;
            let bx = bars_x + fb * (bar_w + bar_gap);
            draw_glass_pill(
                ctx,
                [bx, bars_base_y - bh, bar_w, bh],
                1.3,
                cap_oled_color(
                    [
                        0.35 + accent[0] * 0.65,
                        0.45 + accent[1] * 0.55,
                        0.55 + accent[2] * 0.45,
                    ],
                    bright,
                    (if media.is_playing { 0.86 } else { 0.42 }) * alpha,
                ),
                [0.0; 4],
                0.0,
            );
        }
    }

    let text_x = badge[0] + badge[2] + 12.0;
    let text_w = (bars_x - 10.0 - text_x).max(60.0);
    draw_text(
        ctx,
        dwrite,
        &media.title,
        [text_x, pill[1] + 10.0, text_w, 18.0],
        12.5,
        600,
        cap_oled_color([0.92, 0.95, 0.99], bright, 0.94 * alpha),
        false,
        false,
    );
    if !media.artist.is_empty() {
        draw_text(
            ctx,
            dwrite,
            &media.artist,
            [text_x, pill[1] + 28.0, text_w, 16.0],
            11.0,
            400,
            cap_oled_color([0.66, 0.71, 0.78], bright, 0.80 * alpha),
            false,
            false,
        );
    }

    if media.duration_sec > 0.5 {
        let pct = (media.position_sec / media.duration_sec).clamp(0.0, 1.0) as f32;
        draw_progress_bar(
            ctx,
            [pill[0] + 14.0, pill[1] + pill[3] - 6.0, pill[2] - 28.0, 2.2],
            pct,
            cap_oled_color([1.0, 1.0, 1.0], bright, 0.08 * alpha),
            cap_oled_color([accent[0], accent[1], accent[2]], bright, 0.80 * alpha),
        );
    }
}

fn draw_editorial_clock(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    color: [f32; 4],
) {
    let Some(fmt) = create_editorial_format(dwrite, size, true) else {
        return;
    };
    draw_formatted_text(ctx, &fmt, text, rect, color);
}

fn draw_editorial_subtitle(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    color: [f32; 4],
) {
    let Some(fmt) = create_editorial_format(dwrite, size, false) else {
        return;
    };
    draw_formatted_text(ctx, &fmt, text, rect, color);
}

fn create_editorial_format(
    dwrite: &IDWriteFactory,
    size: f32,
    is_display_clock: bool,
) -> Option<IDWriteTextFormat> {
    let weight = if is_display_clock {
        DWRITE_FONT_WEIGHT_EXTRA_LIGHT
    } else {
        DWRITE_FONT_WEIGHT_MEDIUM
    };
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                w!("Segoe UI Variable Display"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )
            .or_else(|_| {
                let fallback_weight = if is_display_clock {
                    DWRITE_FONT_WEIGHT_LIGHT
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                };
                dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    fallback_weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )
            })
            .ok()?;

        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Some(fmt)
    }
}

fn draw_formatted_text(
    ctx: &ID2D1DeviceContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: [f32; 4],
    color: [f32; 4],
) {
    unsafe {
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let drect = D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            };
            ctx.DrawText(
                &wide,
                fmt,
                &drect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_arc_segment(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    radius: f32,
    start_ang: f32,
    end_ang: f32,
    stroke_w: f32,
    color: [f32; 4],
    stroke: &ID2D1StrokeStyle1,
) {
    let span = (end_ang - start_ang).abs();
    if span < 0.01 {
        return;
    }
    let p0 = D2D_POINT_2F {
        x: cx + radius * start_ang.cos(),
        y: cy + radius * start_ang.sin(),
    };
    let p1 = D2D_POINT_2F {
        x: cx + radius * end_ang.cos(),
        y: cy + radius * end_ang.sin(),
    };
    let Ok(geom) = d2d_factory.CreatePathGeometry() else {
        return;
    };
    if let Ok(sink) = geom.Open() {
        sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: p1,
            size: D2D_SIZE_F {
                width: radius,
                height: radius,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if span > std::f32::consts::PI {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        let _ = sink.Close();
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
            ctx.DrawGeometry(&geom, &brush, stroke_w, stroke);
        }
    }
}

unsafe fn create_round_stroke(d2d_factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle1> {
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
}

unsafe fn create_horizontal_fade_brush(
    ctx: &ID2D1DeviceContext,
    x0: f32,
    x1: f32,
    y: f32,
    mid_color: [f32; 4],
) -> Option<ID2D1LinearGradientBrush> {
    let transparent = D2D1_COLOR_F {
        r: mid_color[0],
        g: mid_color[1],
        b: mid_color[2],
        a: 0.0,
    };
    let peak = d2d_color(mid_color);
    let soft = D2D1_COLOR_F {
        r: mid_color[0],
        g: mid_color[1],
        b: mid_color[2],
        a: mid_color[3] * 0.72,
    };
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: transparent,
        },
        D2D1_GRADIENT_STOP {
            position: 0.22,
            color: soft,
        },
        D2D1_GRADIENT_STOP {
            position: 0.50,
            color: peak,
        },
        D2D1_GRADIENT_STOP {
            position: 0.78,
            color: soft,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: transparent,
        },
    ];
    let rt: &ID2D1RenderTarget = ctx;
    let collection = rt
        .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        .ok()?;
    rt.CreateLinearGradientBrush(
        &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F { x: x0, y },
            endPoint: D2D_POINT_2F { x: x1, y },
        },
        None,
        &collection,
    )
    .ok()
}

fn smoothstep_scalar(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash11(p: f32) -> f32 {
    let s = (p * 127.1).sin() * 43758.547;
    s - s.floor()
}
