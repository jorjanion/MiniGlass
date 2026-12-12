use miniglass_core::AudioOutputDevice;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_speaker_icon, draw_text, draw_text_centered,
    hairline_color, surface_fill,
};

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

pub(super) fn draw_volume_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    devices: &[AudioOutputDevice],
) {
    let mute_lbl = if input.audio.muted { "Unmute" } else { "Mute" };
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Audio & Output",
        Some((mute_lbl, PopupHitKind::ToggleMute)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let card_h = 74.0;
    draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);
    draw_speaker_icon(
        s.ctx,
        s.d2d_factory,
        [px + 12.0, py + 12.0, 20.0, 20.0],
        if input.audio.muted { sec } else { accent },
        input.audio.muted,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        if input.audio.muted {
            "Muted"
        } else {
            "Master Volume"
        },
        [px + 40.0, py + 13.0, 140.0, 18.0],
        12.0,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{:.0}%", input.audio.volume_percent),
        [px + pw - 68.0, py + 12.0, 56.0, 20.0],
        13.2,
        700,
        pri,
        true,
        false,
    );

    let slider_x = px + 14.0;
    let slider_w = (pw - 28.0).max(80.0);
    let slider_hit = [slider_x, py + 38.0, slider_w, 26.0];
    *s.volume_slider_rect = slider_hit;
    s.hits.push(PopupHit {
        rect: slider_hit,
        kind: PopupHitKind::VolumeSlider,
    });

    let track_y = py + 48.0;
    draw_glass_pill(
        s.ctx,
        [slider_x, track_y, slider_w, 6.0],
        3.0,
        surface_fill(input.tokens, 0.16),
        [0.0; 4],
        0.0,
    );
    let frac = (input.audio.volume_percent / 100.0).clamp(0.0, 1.0);
    let fill_col = if input.audio.muted { sec } else { accent };
    if frac > 0.01 {
        draw_glass_pill(
            s.ctx,
            [slider_x, track_y, (slider_w * frac).max(6.0), 6.0],
            3.0,
            fill_col,
            [0.0; 4],
            0.0,
        );
    }
    let thumb_x = (slider_x + slider_w * frac - 7.5).clamp(slider_x - 2.0, slider_x + slider_w - 13.0);
    draw_glass_pill(
        s.ctx,
        [thumb_x, track_y - 4.5, 15.0, 15.0],
        7.5,
        pri,
        [accent[0], accent[1], accent[2], 0.45],
        1.0,
    );

    // Output devices list
    let dev_y = py + card_h + 10.0;
    let dev_h = (py + ph - dev_y).max(90.0);
    draw_glass_pill(s.ctx, [px, dev_y, pw, dev_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("Output Devices ({})", devices.len()),
        [px + 12.0, dev_y + 8.0, pw - 24.0, 15.0],
        10.4,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, dev_y + 27.0, pw - 24.0, line);

    let list_y = dev_y + 33.0;
    let list_h = (dev_h - 40.0).max(40.0);
    let row_h = 34.0;
    *s.max_scroll_y = (devices.len() as f32 * row_h - list_h).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    if devices.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "No active output devices",
            [px + 12.0, list_y, pw - 24.0, list_h],
            11.0,
            500,
            sec,
        );
        return;
    }

    for (i, d) in devices.iter().enumerate() {
        let ry = list_y + i as f32 * row_h - *s.scroll_y;
        if ry + row_h < list_y || ry > list_y + list_h - 10.0 {
            continue;
        }
        let rr = [px + 8.0, ry, pw - 16.0, row_h - 4.0];
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
        let fill = if d.is_default {
            [accent[0], accent[1], accent[2], 0.18]
        } else if hov {
            surface_fill(input.tokens, 0.12)
        } else {
            surface_fill(input.tokens, 0.04)
        };
        let border = if d.is_default {
            [accent[0], accent[1], accent[2], 0.38]
        } else {
            [0.0; 4]
        };
        draw_glass_pill(s.ctx, rr, 9.0, fill, border, 0.8);
        if d.is_default {
            draw_glass_pill(
                s.ctx,
                [rr[0] + 9.0, rr[1] + (rr[3] - 7.0) * 0.5, 7.0, 7.0],
                3.5,
                accent,
                [0.0; 4],
                0.0,
            );
        }
        draw_text(
            s.ctx,
            s.dwrite,
            &d.name,
            [rr[0] + 22.0, rr[1] + 6.0, rr[2] - 32.0, 18.0],
            11.2,
            if d.is_default { 600 } else { 500 },
            pri,
            false,
            true,
        );
        s.hits.push(PopupHit {
            rect: rr,
            kind: PopupHitKind::SelectAudioDevice(i),
        });
    }
}
