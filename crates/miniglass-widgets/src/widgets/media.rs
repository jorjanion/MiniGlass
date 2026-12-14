use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
    D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BRUSH_PROPERTIES, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{MediaSnapshot, ThemeTokens};
use miniglass_render::{
    d2d_color, draw_glass_pill, draw_media_glyph, draw_music_icon, draw_text, draw_text_centered,
    hairline_color, surface_fill, MediaGlyph,
};

use crate::chrome::{draw_equalizer_bars, draw_glowing_progress_bar};
use crate::state::{format_mm_ss, WidgetHit, WidgetHitAction};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_media_player_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    media: &MediaSnapshot,
    audio_spectrum: &[f32; 16],
    seek_preview_sec: Option<f64>,
    album_bmp: Option<&ID2D1Bitmap1>,
    lang: Language,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let soft_fill = surface_fill(tokens, 0.08);
    let is_tall = ih >= 164.0 && iw <= ih * 1.45;
    let has_live_spectrum =
        media.active && media.is_playing && audio_spectrum.iter().any(|&v| v > 0.01);
    let display_pos_sec = seek_preview_sec
        .unwrap_or_else(|| media.live_position_sec())
        .max(0.0);
    let progress = if media.duration_sec > 0.5 {
        (display_pos_sec / media.duration_sec).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let can_seek = media.active && media.duration_sec > 0.5;

    let title = if media.active && !media.title.is_empty() {
        media.title.as_str()
    } else {
        tr(lang, "widgets.no_media")
    };
    let artist = if media.active && !media.artist.is_empty() {
        media.artist.as_str()
    } else {
        "Play audio to control"
    };

    if is_tall {
        let art_sz = (iw * 0.56).min(ih - 118.0).clamp(72.0, 140.0);
        let art_r = [ix + (iw - art_sz) * 0.5, iy, art_sz, art_sz];
        draw_album_artwork(
            ctx,
            d2d_factory,
            art_r,
            18.0,
            tokens,
            accent,
            album_bmp,
            media.is_playing,
        );
        if has_live_spectrum {
            let spec_pill = [
                art_r[0] + 6.0,
                art_r[1] + art_sz - 22.0,
                (art_sz - 12.0).max(24.0),
                16.0,
            ];
            draw_glass_pill(
                ctx,
                spec_pill,
                8.0,
                [0.02, 0.03, 0.05, if tokens.oled_pure { 0.72 } else { 0.56 }],
                hairline_color(tokens, 0.16),
                0.6,
            );
            draw_audio_spectrum_bars(
                ctx,
                [
                    spec_pill[0] + 5.0,
                    spec_pill[1] + 2.5,
                    (spec_pill[2] - 10.0).max(16.0),
                    spec_pill[3] - 5.0,
                ],
                audio_spectrum,
                accent,
                tokens.oled_pure,
            );
        }

        let info_y = art_r[1] + art_sz + 12.0;
        draw_text_centered(
            ctx,
            dwrite,
            title,
            [ix, info_y, iw, 20.0],
            15.0,
            600,
            text_pri,
        );
        draw_text_centered(
            ctx,
            dwrite,
            artist,
            [ix, info_y + 20.0, iw, 16.0],
            11.5,
            400,
            text_sec,
        );

        let bar_y = info_y + 44.0;
        draw_glowing_progress_bar(
            ctx,
            [ix, bar_y, iw, 4.0],
            progress,
            soft_fill,
            accent,
            can_seek,
        );
        if can_seek {
            hits.push(WidgetHit {
                rect: [ix, bar_y - 7.0, iw, 18.0],
                action: WidgetHitAction::MediaSeek {
                    bar_x: ix,
                    bar_w: iw,
                    duration_sec: media.duration_sec,
                },
            });
        }
        draw_media_timestamps(
            ctx,
            dwrite,
            [ix, bar_y + 7.0, iw, 14.0],
            media,
            display_pos_sec,
            text_sec,
        );

        let ctrl_y = bar_y + 24.0;
        draw_media_transport(
            ctx,
            d2d_factory,
            ix + iw * 0.5,
            ctrl_y,
            44.0,
            tokens,
            accent,
            media.active,
            media.is_playing,
            hits,
        );
        return;
    }

    let art_sz = (ih + 2.0).clamp(72.0, 100.0);
    let art_y = iy + (ih - art_sz) * 0.5;
    let art_r = [ix, art_y, art_sz, art_sz];
    draw_album_artwork(
        ctx,
        d2d_factory,
        art_r,
        16.0,
        tokens,
        accent,
        album_bmp,
        media.is_playing,
    );

    let tx = ix + art_sz + 16.0;
    let tw = (ix + iw - tx).max(80.0);

    let eq_w = if has_live_spectrum {
        if tw >= 150.0 {
            58.0
        } else {
            38.0
        }
    } else if media.active && media.is_playing {
        20.0
    } else {
        0.0
    };
    draw_text(
        ctx,
        dwrite,
        title,
        [tx, art_y + 1.0, (tw - eq_w).max(40.0), 21.0],
        15.0,
        600,
        text_pri,
        false,
        false,
    );
    if has_live_spectrum {
        let bars_w = (eq_w - 6.0).max(28.0);
        draw_audio_spectrum_bars(
            ctx,
            [tx + tw - bars_w, art_y + 4.0, bars_w, 14.0],
            audio_spectrum,
            accent,
            tokens.oled_pure,
        );
    } else if media.active && media.is_playing {
        draw_equalizer_bars(ctx, [tx + tw - 14.0, art_y + 5.0, 14.0, 12.0], accent);
    }
    draw_text(
        ctx,
        dwrite,
        artist,
        [tx, art_y + 22.0, tw, 17.0],
        12.0,
        400,
        text_sec,
        false,
        false,
    );

    let bar_y = art_y + 42.5;
    draw_glowing_progress_bar(
        ctx,
        [tx, bar_y, tw, 4.0],
        progress,
        soft_fill,
        accent,
        can_seek,
    );
    if can_seek {
        hits.push(WidgetHit {
            rect: [tx, bar_y - 7.0, tw, 18.0],
            action: WidgetHitAction::MediaSeek {
                bar_x: tx,
                bar_w: tw,
                duration_sec: media.duration_sec,
            },
        });
    }
    draw_media_timestamps(
        ctx,
        dwrite,
        [tx, bar_y + 6.0, tw, 13.0],
        media,
        display_pos_sec,
        text_sec,
    );

    let ctrl_cy = art_y + art_sz - 13.0;
    let span = (tw * 0.30).clamp(36.0, 48.0);
    draw_media_transport(
        ctx,
        d2d_factory,
        tx + tw * 0.5,
        ctrl_cy,
        span,
        tokens,
        accent,
        media.active,
        media.is_playing,
        hits,
    );
}

fn draw_media_timestamps(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    rect: [f32; 4],
    media: &MediaSnapshot,
    display_pos_sec: f64,
    color: [f32; 4],
) {
    let (pos_s, dur_s) = if media.active && media.duration_sec > 0.5 {
        (
            format_mm_ss(display_pos_sec),
            format_mm_ss(media.duration_sec),
        )
    } else {
        ("--:--".to_string(), "--:--".to_string())
    };
    let muted = [color[0], color[1], color[2], color[3] * 0.85];
    draw_text(
        ctx,
        dwrite,
        &pos_s,
        [rect[0], rect[1], rect[2] * 0.5, rect[3]],
        9.5,
        500,
        muted,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        &dur_s,
        [rect[0] + rect[2] * 0.5, rect[1], rect[2] * 0.5, rect[3]],
        9.5,
        500,
        muted,
        true,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_media_transport(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    span: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    media_active: bool,
    is_playing: bool,
    hits: &mut Vec<WidgetHit>,
) {
    let play_w = 40.0;
    let play_h = 28.0;
    let side_sz = 30.0;
    let prev_r = [
        cx - span - side_sz * 0.5,
        cy - side_sz * 0.5,
        side_sz,
        side_sz,
    ];
    let play_r = [cx - play_w * 0.5, cy - play_h * 0.5, play_w, play_h];
    let next_r = [
        cx + span - side_sz * 0.5,
        cy - side_sz * 0.5,
        side_sz,
        side_sz,
    ];

    let (play_fill, play_border, play_icon_col) = if !media_active {
        (
            surface_fill(tokens, 0.11),
            hairline_color(tokens, 0.16),
            tokens.text_primary,
        )
    } else if is_playing {
        (
            [
                accent[0],
                accent[1],
                accent[2],
                if tokens.dark { 0.28 } else { 0.84 },
            ],
            [accent[0], accent[1], accent[2], 0.45],
            if tokens.dark {
                tokens.text_primary
            } else {
                [0.98, 0.99, 1.0, 0.98]
            },
        )
    } else {
        (
            surface_fill(tokens, 0.15),
            hairline_color(tokens, 0.22),
            tokens.text_primary,
        )
    };
    let side_icon_col = [
        tokens.text_primary[0],
        tokens.text_primary[1],
        tokens.text_primary[2],
        tokens.text_primary[3] * 0.84,
    ];

    draw_glass_pill(ctx, play_r, play_h * 0.5, play_fill, play_border, 0.8);
    draw_media_glyph(ctx, d2d_factory, prev_r, MediaGlyph::Prev, side_icon_col);
    draw_media_glyph(
        ctx,
        d2d_factory,
        play_r,
        if is_playing {
            MediaGlyph::Pause
        } else {
            MediaGlyph::Play
        },
        play_icon_col,
    );
    draw_media_glyph(ctx, d2d_factory, next_r, MediaGlyph::Next, side_icon_col);

    hits.push(WidgetHit {
        rect: prev_r,
        action: WidgetHitAction::MediaPrev,
    });
    hits.push(WidgetHit {
        rect: play_r,
        action: WidgetHitAction::MediaPlayPause,
    });
    hits.push(WidgetHit {
        rect: next_r,
        action: WidgetHitAction::MediaNext,
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_album_artwork(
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
        draw_glass_pill(ctx, rect, radius, [0.0; 4], hairline_color(tokens, 0.20), 0.9);
        return;
    }

    // Cohesive translucent frosted glass tile matching the rest of the widgets
    let base_fill = surface_fill(tokens, if tokens.dark { 0.09 } else { 0.12 });
    draw_glass_pill(ctx, rect, radius, base_fill, [0.0; 4], 0.0);

    unsafe {
        let rt: &ID2D1RenderTarget = ctx;
        let (sheen_top, sheen_bot) = if tokens.oled_pure {
            (0.04, 0.01)
        } else if tokens.dark {
            (0.10, 0.02)
        } else {
            (0.34, 0.08)
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: d2d_color([1.0, 1.0, 1.0, sheen_top]),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: d2d_color([1.0, 1.0, 1.0, sheen_bot]),
            },
        ];
        if let Ok(col) =
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let lg_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect[0],
                    y: rect[1],
                },
                endPoint: D2D_POINT_2F {
                    x: rect[0] + rect[2],
                    y: rect[1] + rect[3],
                },
            };
            if let Ok(lg) = ctx.CreateLinearGradientBrush(&lg_props, None, &col) {
                ctx.FillRoundedRectangle(&rr, &lg);
            }
        }

        if is_playing {
            let wash = [
                accent[0],
                accent[1],
                accent[2],
                if tokens.oled_pure { 0.08 } else { 0.12 },
            ];
            if let Ok(wash_brush) = ctx.CreateSolidColorBrush(&d2d_color(wash), None) {
                ctx.FillRoundedRectangle(&rr, &wash_brush);
            }
        }

        // Delicate etched concentric glass rings
        let cx = rect[0] + rect[2] * 0.5;
        let cy = rect[1] + rect[3] * 0.5;
        let disc_r = rect[2].min(rect[3]) * 0.37;
        for (frac, alpha) in [(0.88, 0.14), (0.56, 0.08)] {
            if let Ok(ring_brush) =
                ctx.CreateSolidColorBrush(&d2d_color(hairline_color(tokens, alpha)), None)
            {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: disc_r * frac,
                        radiusY: disc_r * frac,
                    },
                    &ring_brush,
                    0.85,
                    None,
                );
            }
        }
    }

    let note_sz = rect[2].min(rect[3]) * 0.42;
    draw_music_icon(
        ctx,
        d2d_factory,
        [
            rect[0] + (rect[2] - note_sz) * 0.5,
            rect[1] + (rect[3] - note_sz) * 0.5,
            note_sz,
            note_sz,
        ],
        if is_playing {
            tokens.text_primary
        } else {
            tokens.text_secondary
        },
    );
    draw_glass_pill(ctx, rect, radius, [0.0; 4], hairline_color(tokens, 0.20), 0.8);
}

fn draw_audio_spectrum_bars(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    bands: &[f32; 16],
    accent: [f32; 4],
    oled_pure: bool,
) {
    let [rx, ry, rw, rh] = rect;
    if rw < 12.0 || rh < 4.0 {
        return;
    }
    let bar_count: usize = if rw >= 48.0 { 16 } else { 8 };
    let gap = if bar_count == 16 { 1.3 } else { 1.8 };
    let bar_w = ((rw - gap * (bar_count as f32 - 1.0)) / bar_count as f32).max(1.4);
    let step = 16 / bar_count;
    let luma_scale = if oled_pure { 0.65 } else { 1.0 };

    for i in 0..bar_count {
        let mut level = 0.0f32;
        for k in 0..step {
            level += bands[i * step + k].clamp(0.0, 1.0);
        }
        level /= step as f32;
        let shaped = level.powf(0.82).clamp(0.0, 1.0);
        let bh = (2.0 + shaped * (rh - 2.0)).clamp(2.0, rh);
        let bx = rx + i as f32 * (bar_w + gap);
        let by = ry + (rh - bh);
        let freq_t = i as f32 / (bar_count.saturating_sub(1).max(1) as f32);
        let col = [
            ((accent[0] * (1.0 - 0.22 * freq_t) + 0.22 * freq_t) * luma_scale).clamp(0.0, 1.0),
            ((accent[1] * (1.0 - 0.12 * freq_t) + 0.18 * freq_t) * luma_scale).clamp(0.0, 1.0),
            ((accent[2] * (1.0 - 0.05 * freq_t) + 0.20 * freq_t) * luma_scale).clamp(0.0, 1.0),
            (accent[3] * (0.52 + 0.44 * shaped)).clamp(0.0, 1.0),
        ];
        draw_glass_pill(ctx, [bx, by, bar_w, bh], bar_w * 0.5, col, [0.0; 4], 0.0);
    }
}
