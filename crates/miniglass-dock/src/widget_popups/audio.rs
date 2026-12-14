use miniglass_core::i18n::tr;
use miniglass_core::{AudioAppSession, AudioOutputDevice};
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_speaker_icon, draw_text, draw_text_centered,
    hairline_color, surface_fill,
};

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

pub(super) fn sort_app_sessions(sessions: &mut [AudioAppSession]) {
    sessions.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| (a.pid == 0).cmp(&(b.pid == 0)))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
}

pub(super) fn session_target_id(session: &AudioAppSession) -> String {
    if !session.session_id.is_empty() {
        session.session_id.clone()
    } else {
        session.pid.to_string()
    }
}

pub(super) fn draw_volume_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    devices: &[AudioOutputDevice],
    app_sessions: &[AudioAppSession],
) {
    let lang = input.cfg.language;
    let mute_lbl = if input.audio.muted {
        tr(lang, "audio.unmute")
    } else {
        tr(lang, "audio.mute")
    };
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        tr(lang, "audio.title"),
        Some((mute_lbl, PopupHitKind::ToggleMute)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    // 1. Master Volume card
    let card_h = 72.0;
    draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);
    draw_speaker_icon(
        s.ctx,
        s.d2d_factory,
        [px + 12.0, py + 11.0, 20.0, 20.0],
        if input.audio.muted { sec } else { accent },
        input.audio.muted,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        if input.audio.muted {
            tr(lang, "audio.muted")
        } else {
            tr(lang, "audio.master_volume")
        },
        [px + 40.0, py + 12.0, 140.0, 18.0],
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
        [px + pw - 68.0, py + 11.0, 56.0, 20.0],
        13.2,
        700,
        pri,
        true,
        false,
    );

    let slider_x = px + 14.0;
    let slider_w = (pw - 28.0).max(80.0);
    let slider_hit = [slider_x, py + 36.0, slider_w, 26.0];
    *s.volume_slider_rect = slider_hit;
    s.hits.push(PopupHit {
        rect: slider_hit,
        kind: PopupHitKind::VolumeSlider,
    });

    let track_y = py + 46.0;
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
    let thumb_x =
        (slider_x + slider_w * frac - 7.5).clamp(slider_x - 2.0, slider_x + slider_w - 13.0);
    draw_glass_pill(
        s.ctx,
        [thumb_x, track_y - 4.5, 15.0, 15.0],
        7.5,
        pri,
        [accent[0], accent[1], accent[2], 0.45],
        1.0,
    );

    // 2. App Volume Mixer card
    let mixer_y = py + card_h + 10.0;
    let mixer_h = if app_sessions.is_empty() {
        66.0
    } else {
        (36.0 + (app_sessions.len().min(3) as f32) * 46.0 + 6.0).min(182.0)
    };
    let mixer_card = [px, mixer_y, pw, mixer_h];
    *s.app_mixer_rect = mixer_card;
    s.app_slider_rects.clear();

    draw_glass_pill(s.ctx, mixer_card, 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{} ({})", tr(lang, "audio.app_volume"), app_sessions.len()),
        [px + 12.0, mixer_y + 8.0, pw - 24.0, 15.0],
        10.4,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, mixer_y + 26.0, pw - 24.0, line);

    let mixer_list_y = mixer_y + 32.0;
    let mixer_list_h = (mixer_h - 38.0).max(28.0);
    let app_row_h = 46.0;
    *s.app_mixer_max_scroll_y = (app_sessions.len() as f32 * app_row_h - mixer_list_h).max(0.0);
    *s.app_mixer_scroll_y = (*s.app_mixer_scroll_y).clamp(0.0, *s.app_mixer_max_scroll_y);

    if app_sessions.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "audio.no_apps"),
            [px + 12.0, mixer_list_y, pw - 24.0, mixer_list_h],
            10.8,
            500,
            sec,
        );
    } else {
        for (i, sess) in app_sessions.iter().enumerate() {
            let ry = mixer_list_y + i as f32 * app_row_h - *s.app_mixer_scroll_y;
            if ry + app_row_h < mixer_list_y + 2.0 || ry > mixer_list_y + mixer_list_h - 10.0 {
                continue;
            }
            let rr = [px + 8.0, ry, pw - 16.0, app_row_h - 4.0];
            let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
            draw_glass_pill(
                s.ctx,
                rr,
                9.0,
                surface_fill(input.tokens, if hov { 0.10 } else { 0.04 }),
                [0.0; 4],
                0.0,
            );

            // Active status dot
            let dot_col = if sess.muted {
                [sec[0], sec[1], sec[2], 0.45]
            } else if sess.is_active {
                accent
            } else {
                [sec[0], sec[1], sec[2], 0.65]
            };
            draw_glass_pill(
                s.ctx,
                [rr[0] + 8.0, rr[1] + 9.0, 6.0, 6.0],
                3.0,
                dot_col,
                [0.0; 4],
                0.0,
            );

            // Per-app mute toggle button on the right
            let mute_btn = [rr[0] + rr[2] - 28.0, rr[1] + 3.0, 24.0, 20.0];
            let mute_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, mute_btn));
            draw_glass_pill(
                s.ctx,
                mute_btn,
                6.0,
                if sess.muted {
                    [accent[0], accent[1], accent[2], if mute_hov { 0.28 } else { 0.18 }]
                } else {
                    surface_fill(input.tokens, if mute_hov { 0.16 } else { 0.08 })
                },
                hairline_color(input.tokens, 0.16),
                0.65,
            );
            draw_speaker_icon(
                s.ctx,
                s.d2d_factory,
                [mute_btn[0] + 5.0, mute_btn[1] + 3.0, 14.0, 14.0],
                if sess.muted { sec } else { pri },
                sess.muted,
            );
            s.hits.push(PopupHit {
                rect: mute_btn,
                kind: PopupHitKind::ToggleAppMute(i),
            });

            // App name and percentage
            let pct_w = 34.0;
            let sess_display = if sess.pid == 0 && sess.name == "System Sounds" {
                tr(lang, "audio.system_sounds")
            } else {
                sess.name.as_str()
            };
            draw_text(
                s.ctx,
                s.dwrite,
                sess_display,
                [rr[0] + 20.0, rr[1] + 4.0, (rr[2] - 20.0 - pct_w - 34.0).max(40.0), 16.0],
                10.8,
                if sess.is_active { 600 } else { 500 },
                if sess.muted { sec } else { pri },
                false,
                true,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{:.0}%", sess.volume),
                [mute_btn[0] - pct_w - 4.0, rr[1] + 4.5, pct_w, 15.0],
                10.2,
                600,
                sec,
                true,
                false,
            );

            // Draggable per-app slider
            let app_slider_x = rr[0] + 10.0;
            let app_slider_w = (rr[2] - 20.0).max(60.0);
            let app_slider_hit = [app_slider_x, rr[1] + 22.0, app_slider_w, 18.0];
            s.app_slider_rects.push((i, app_slider_hit));
            s.hits.push(PopupHit {
                rect: app_slider_hit,
                kind: PopupHitKind::AppVolumeSlider(i),
            });

            let app_track_y = rr[1] + 29.0;
            draw_glass_pill(
                s.ctx,
                [app_slider_x, app_track_y, app_slider_w, 4.5],
                2.25,
                surface_fill(input.tokens, 0.16),
                [0.0; 4],
                0.0,
            );
            let app_frac = (sess.volume / 100.0).clamp(0.0, 1.0);
            let app_fill = if sess.muted { sec } else { accent };
            if app_frac > 0.01 {
                draw_glass_pill(
                    s.ctx,
                    [app_slider_x, app_track_y, (app_slider_w * app_frac).max(4.5), 4.5],
                    2.25,
                    app_fill,
                    [0.0; 4],
                    0.0,
                );
            }
            let app_thumb_x = (app_slider_x + app_slider_w * app_frac - 5.5)
                .clamp(app_slider_x - 1.0, app_slider_x + app_slider_w - 10.0);
            draw_glass_pill(
                s.ctx,
                [app_thumb_x, app_track_y - 3.25, 11.0, 11.0],
                5.5,
                pri,
                [app_fill[0], app_fill[1], app_fill[2], 0.45],
                0.85,
            );
        }
    }

    // 3. Output devices list
    let dev_y = mixer_y + mixer_h + 10.0;
    let dev_h = (py + ph - dev_y).max(78.0);
    draw_glass_pill(s.ctx, [px, dev_y, pw, dev_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{} ({})", tr(lang, "audio.output_devices"), devices.len()),
        [px + 12.0, dev_y + 8.0, pw - 24.0, 15.0],
        10.4,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, dev_y + 26.0, pw - 24.0, line);

    let list_y = dev_y + 32.0;
    let list_h = (dev_h - 38.0).max(36.0);
    let row_h = 32.0;
    *s.max_scroll_y = (devices.len() as f32 * row_h - list_h).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    if devices.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "audio.no_output_devices"),
            [px + 12.0, list_y, pw - 24.0, list_h],
            11.0,
            500,
            sec,
        );
        return;
    }

    for (i, d) in devices.iter().enumerate() {
        let ry = list_y + i as f32 * row_h - *s.scroll_y;
        if ry + row_h < list_y || ry > list_y + list_h - 8.0 {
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
            [rr[0] + 22.0, rr[1] + 5.0, rr[2] - 32.0, 18.0],
            11.0,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, pid: u32, name: &str, active: bool) -> AudioAppSession {
        AudioAppSession {
            session_id: id.into(),
            pid,
            name: name.into(),
            volume: 80.0,
            muted: false,
            is_active: active,
        }
    }

    #[test]
    fn sorts_active_app_sessions_first_and_system_sounds_after_apps() {
        let mut list = vec![
            session("s1", 0, "System Sounds", false),
            session("s2", 100, "Spotify", true),
            session("s3", 200, "Discord", false),
            session("s4", 300, "Chrome", true),
        ];
        sort_app_sessions(&mut list);
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Chrome", "Spotify", "Discord", "System Sounds"]);
    }

    #[test]
    fn session_target_id_prefers_session_id_then_pid() {
        let with_id = session("sess-abc", 42, "App", true);
        assert_eq!(session_target_id(&with_id), "sess-abc");
        let without_id = session("", 42, "App", true);
        assert_eq!(session_target_id(&without_id), "42");
    }
}
