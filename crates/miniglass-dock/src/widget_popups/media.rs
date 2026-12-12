use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;

use miniglass_core::i18n::tr;
use miniglass_core::LyricsStatus;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_media_glyph, draw_text, draw_text_centered,
    hairline_color, surface_fill, MediaGlyph,
};

use crate::widgets_render::draw_rounded_album_art;

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

fn format_mm_ss(sec: f64) -> String {
    let s = sec.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub(super) fn draw_media_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    album_bmp: Option<&ID2D1Bitmap1>,
) {
    let lang = input.cfg.language;
    let (px, py, pw, ph) =
        draw_popup_header(s, input.tokens, tr(lang, "widgets.media_player"), None);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let card_h = 128.0;
    draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);

    let art_r = [px + 10.0, py + 10.0, 74.0, 74.0];
    draw_rounded_album_art(
        s.ctx,
        s.d2d_factory,
        art_r,
        12.0,
        input.tokens,
        accent,
        album_bmp,
        input.media.is_playing,
    );

    let tx = px + 94.0;
    let tw = (pw - 104.0).max(80.0);
    if input.media.active && !input.media.title.is_empty() {
        draw_text(
            s.ctx,
            s.dwrite,
            &input.media.title,
            [tx, py + 11.0, tw, 20.0],
            13.6,
            600,
            pri,
            false,
            true,
        );
        let artist_txt = if input.media.artist.trim().is_empty() {
            "Unknown Artist"
        } else {
            &input.media.artist
        };
        draw_text(
            s.ctx,
            s.dwrite,
            artist_txt,
            [tx, py + 32.0, tw, 16.0],
            11.4,
            500,
            sec,
            false,
            true,
        );
        if !input.media.album.trim().is_empty() {
            draw_text(
                s.ctx,
                s.dwrite,
                &input.media.album,
                [tx, py + 49.0, tw, 15.0],
                10.2,
                400,
                [sec[0], sec[1], sec[2], 0.72],
                false,
                true,
            );
        }

        // Transport controls row inside right side of card
        let prev_r = [tx, py + 66.0, 28.0, 24.0];
        let play_r = [tx + 34.0, py + 65.0, 34.0, 26.0];
        let next_r = [tx + 74.0, py + 66.0, 28.0, 24.0];
        draw_glass_pill(
            s.ctx,
            prev_r,
            8.0,
            surface_fill(
                input.tokens,
                if s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, prev_r)) {
                    0.16
                } else {
                    0.07
                },
            ),
            [0.0; 4],
            0.0,
        );
        draw_glass_pill(
            s.ctx,
            play_r,
            9.0,
            [accent[0], accent[1], accent[2], 0.24],
            [accent[0], accent[1], accent[2], 0.40],
            0.8,
        );
        draw_glass_pill(
            s.ctx,
            next_r,
            8.0,
            surface_fill(
                input.tokens,
                if s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, next_r)) {
                    0.16
                } else {
                    0.07
                },
            ),
            [0.0; 4],
            0.0,
        );
        draw_media_glyph(s.ctx, s.d2d_factory, prev_r, MediaGlyph::Prev, pri);
        draw_media_glyph(
            s.ctx,
            s.d2d_factory,
            play_r,
            if input.media.is_playing {
                MediaGlyph::Pause
            } else {
                MediaGlyph::Play
            },
            pri,
        );
        draw_media_glyph(s.ctx, s.d2d_factory, next_r, MediaGlyph::Next, pri);
        s.hits.push(PopupHit {
            rect: prev_r,
            kind: PopupHitKind::MediaPrev,
        });
        s.hits.push(PopupHit {
            rect: play_r,
            kind: PopupHitKind::MediaPlayPause,
        });
        s.hits.push(PopupHit {
            rect: next_r,
            kind: PopupHitKind::MediaNext,
        });
    } else {
        draw_text(
            s.ctx,
            s.dwrite,
            tr(lang, "widgets.no_media"),
            [tx, py + 22.0, tw, 20.0],
            13.2,
            600,
            pri,
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            "Start playback on Spotify or browser",
            [tx, py + 44.0, tw, 16.0],
            10.8,
            400,
            sec,
            false,
            true,
        );
    }

    // Progress bar inside card bottom (click or drag to seek)
    let bar_x = px + 12.0;
    let bar_w = pw - 24.0;
    let bar_y = py + 102.0;
    let live_pos = s
        .media_seek_preview
        .unwrap_or_else(|| input.media.live_position_sec())
        .max(0.0);
    let can_seek = input.media.active && input.media.duration_sec > 0.5;
    let prog = if can_seek {
        (live_pos / input.media.duration_sec).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    *s.media_seek_bar_rect = [bar_x, bar_y, bar_w, 4.5];
    *s.media_duration_sec = input.media.duration_sec;

    draw_glass_pill(
        s.ctx,
        [bar_x, bar_y, bar_w, 4.5],
        2.25,
        surface_fill(input.tokens, 0.14),
        [0.0; 4],
        0.0,
    );
    let filled_w = if prog > 0.005 {
        let w = (bar_w * prog).max(4.5);
        draw_glass_pill(
            s.ctx,
            [bar_x, bar_y, w, 4.5],
            2.25,
            accent,
            [0.0; 4],
            0.0,
        );
        w
    } else {
        0.0
    };
    if can_seek {
        let hit_r = [bar_x, bar_y - 7.0, bar_w, 18.5];
        let hovering_seek = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, hit_r));
        let kd = if hovering_seek || s.media_seek_preview.is_some() {
            10.0
        } else {
            7.5
        };
        let kx = (bar_x + filled_w - kd * 0.5).clamp(bar_x, bar_x + bar_w - kd);
        let ky = bar_y + (4.5 - kd) * 0.5;
        draw_glass_pill(
            s.ctx,
            [kx, ky, kd, kd],
            kd * 0.5,
            [0.98, 0.99, 1.0, 0.96],
            [0.0; 4],
            0.0,
        );
        s.hits.push(PopupHit {
            rect: hit_r,
            kind: PopupHitKind::MediaSeek,
        });
    }
    draw_text(
        s.ctx,
        s.dwrite,
        &format_mm_ss(live_pos),
        [bar_x, bar_y + 7.0, 52.0, 14.0],
        9.6,
        500,
        sec,
        false,
        false,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &format_mm_ss(input.media.duration_sec),
        [bar_x + bar_w - 52.0, bar_y + 7.0, 52.0, 14.0],
        9.6,
        500,
        sec,
        true,
        false,
    );

    // Lyrics card below
    let ly_y = py + card_h + 10.0;
    let ly_h = (py + ph - ly_y).max(80.0);
    draw_glass_pill(s.ctx, [px, ly_y, pw, ly_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        if input.lyrics.is_synced {
            "Synced Lyrics"
        } else {
            "Lyrics"
        },
        [px + 12.0, ly_y + 8.0, pw - 24.0, 16.0],
        10.6,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, ly_y + 27.0, pw - 24.0, line);

    let body_y = ly_y + 33.0;
    let body_h = (ly_h - 40.0).max(40.0);
    let body_w = pw - 24.0;

    if !input.media.active || input.media.title.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Play a track to see live lyrics",
            [px + 12.0, body_y, body_w, body_h],
            11.8,
            500,
            sec,
        );
        return;
    }

    if input.lyrics.is_synced && !input.lyrics.lines.is_empty() {
        let cur_idx = input.lyrics.active_index.unwrap_or(0);
        let start = cur_idx.saturating_sub(1);
        let mut cy = body_y + 2.0;
        for offset in 0..5usize {
            let idx = start + offset;
            let Some(l) = input.lyrics.lines.get(idx) else {
                break;
            };
            let is_cur = idx == cur_idx && input.lyrics.active_index.is_some();
            let row_h = if is_cur { 34.0 } else { 25.0 };
            if cy + row_h > body_y + body_h {
                break;
            }
            if is_cur {
                draw_glass_pill(
                    s.ctx,
                    [px + 8.0, cy, pw - 16.0, row_h],
                    9.0,
                    [accent[0], accent[1], accent[2], 0.18],
                    [accent[0], accent[1], accent[2], 0.34],
                    0.75,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &l.text,
                    [px + 16.0, cy + 6.0, body_w - 8.0, row_h - 8.0],
                    12.6,
                    700,
                    pri,
                    false,
                    true,
                );
            } else {
                let alpha = if idx < cur_idx {
                    0.42
                } else {
                    match idx - cur_idx {
                        1 => 0.74,
                        2 => 0.54,
                        _ => 0.38,
                    }
                };
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &l.text,
                    [px + 14.0, cy + 4.0, body_w - 4.0, row_h - 4.0],
                    11.0,
                    500,
                    [pri[0], pri[1], pri[2], alpha],
                    false,
                    true,
                );
            }
            cy += row_h + 3.0;
        }
    } else if !input.lyrics.plain_lines.is_empty() {
        let line_h = 20.0;
        let total_h = input.lyrics.plain_lines.len() as f32 * line_h;
        *s.max_scroll_y = (total_h - body_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);
        for (i, txt) in input.lyrics.plain_lines.iter().enumerate() {
            let y = body_y + i as f32 * line_h - *s.scroll_y;
            if y + line_h < body_y || y > body_y + body_h - 14.0 {
                continue;
            }
            draw_text(
                s.ctx,
                s.dwrite,
                txt,
                [px + 12.0, y, body_w, line_h],
                11.0,
                400,
                [pri[0], pri[1], pri[2], 0.85],
                false,
                true,
            );
        }
    } else {
        let msg = match input.lyrics.status {
            LyricsStatus::Loading => "Searching lyrics on LRCLIB...",
            LyricsStatus::NotFound => "No lyrics found for this track",
            _ => "Waiting for lyrics...",
        };
        draw_text_centered(
            s.ctx,
            s.dwrite,
            msg,
            [px + 12.0, body_y, body_w, body_h],
            11.8,
            500,
            sec,
        );
    }
}
