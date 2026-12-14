use std::time::{SystemTime, UNIX_EPOCH};

use miniglass_core::i18n::{tr, Language};
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use crate::render_dock_widgets::draw_bell_icon;

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

#[cfg(test)]
pub(super) fn format_relative_time(timestamp_unix: i64, now_unix: i64) -> String {
    format_relative_time_localized(timestamp_unix, now_unix, Language::En)
}

pub(super) fn format_relative_time_localized(
    timestamp_unix: i64,
    now_unix: i64,
    lang: Language,
) -> String {
    if timestamp_unix <= 0 || now_unix <= 0 {
        return String::new();
    }
    let diff = (now_unix - timestamp_unix).max(0);
    if diff < 60 {
        tr(lang, "notifications.just_now").to_string()
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3600)
    } else {
        format!("{}d", diff / 86_400)
    }
}

pub(crate) fn format_unread_badge(count: usize) -> Option<String> {
    if count == 0 {
        None
    } else if count > 99 {
        Some("99+".to_string())
    } else {
        Some(count.to_string())
    }
}

pub(super) fn draw_notifications_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let lang = input.cfg.language;
    let snap = input.notifications;
    let right_btn = if snap.access_available && !snap.items.is_empty() {
        Some((
            tr(lang, "notifications.clear_all"),
            PopupHitKind::ClearAllNotifications,
        ))
    } else {
        Some(("Win+N", PopupHitKind::OpenNativeNotifications))
    };
    let (px, py, pw, ph) =
        draw_popup_header(s, input.tokens, tr(lang, "notifications.title"), right_btn);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let footer_h = 34.0;
    let footer_y = py + ph - footer_h;

    if !snap.access_available {
        let card_h = (footer_y - py - 10.0).max(120.0);
        draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);

        let icon_r = [px + (pw - 32.0) * 0.5, py + 28.0, 32.0, 32.0];
        draw_bell_icon(s.ctx, s.d2d_factory, icon_r, accent);

        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "notifications.unavailable"),
            [px + 16.0, py + 72.0, pw - 32.0, 22.0],
            12.4,
            600,
            pri,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "notifications.access_denied"),
            [px + 18.0, py + 104.0, pw - 36.0, 96.0],
            10.6,
            400,
            sec,
        );
        *s.max_scroll_y = 0.0;
        *s.scroll_y = 0.0;
    } else if snap.items.is_empty() {
        let card_h = (footer_y - py - 10.0).max(120.0);
        draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);

        let icon_r = [px + (pw - 30.0) * 0.5, py + card_h * 0.32 - 15.0, 30.0, 30.0];
        draw_bell_icon(s.ctx, s.d2d_factory, icon_r, sec);
        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "notifications.empty"),
            [px + 16.0, icon_r[1] + 40.0, pw - 32.0, 22.0],
            12.0,
            600,
            pri,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "notifications.all_caught_up"),
            [px + 16.0, icon_r[1] + 64.0, pw - 32.0, 20.0],
            10.6,
            400,
            sec,
        );
        *s.max_scroll_y = 0.0;
        *s.scroll_y = 0.0;
    } else {
        let list_card_h = (footer_y - py - 10.0).max(100.0);
        draw_glass_pill(s.ctx, [px, py, pw, list_card_h], 14.0, soft, line, 0.8);

        let header_str = if snap.unread_count > 0 {
            format!(
                "{} ({}, {} {})",
                tr(lang, "notifications.recent"),
                snap.items.len(),
                snap.unread_count,
                tr(lang, "notifications.unread")
            )
        } else {
            format!("{} ({})", tr(lang, "notifications.recent"), snap.items.len())
        };
        draw_text(
            s.ctx,
            s.dwrite,
            &header_str,
            [px + 12.0, py + 8.0, pw - 24.0, 15.0],
            10.4,
            600,
            sec,
            false,
            false,
        );
        draw_hairline_h(s.ctx, px + 12.0, py + 26.0, pw - 24.0, line);

        let list_y = py + 32.0;
        let list_h = (list_card_h - 38.0).max(40.0);
        let row_h = 68.0;
        *s.max_scroll_y = (snap.items.len() as f32 * row_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        for (idx, item) in snap.items.iter().enumerate() {
            let ry = list_y + idx as f32 * row_h - *s.scroll_y;
            if ry + row_h < list_y + 2.0 || ry > list_y + list_h - 10.0 {
                continue;
            }
            let rr = [px + 8.0, ry, pw - 16.0, row_h - 6.0];
            let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
            draw_glass_pill(
                s.ctx,
                rr,
                10.0,
                surface_fill(input.tokens, if hov { 0.11 } else { 0.05 }),
                hairline_color(input.tokens, 0.12),
                0.65,
            );

            // Dismiss button (top right of card)
            let dismiss_btn = [rr[0] + rr[2] - 24.0, rr[1] + 6.0, 18.0, 18.0];
            let dismiss_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, dismiss_btn));
            draw_glass_pill(
                s.ctx,
                dismiss_btn,
                6.0,
                surface_fill(input.tokens, if dismiss_hov { 0.20 } else { 0.08 }),
                [0.0; 4],
                0.0,
            );
            draw_text_centered(s.ctx, s.dwrite, "x", dismiss_btn, 10.0, 600, pri);
            s.hits.push(PopupHit {
                rect: dismiss_btn,
                kind: PopupHitKind::DismissNotification(item.id),
            });

            // App name and relative timestamp
            let app_label = if item.app_name.trim().is_empty() {
                "Windows"
            } else {
                item.app_name.as_str()
            };
            let rel_time = format_relative_time_localized(item.timestamp_unix, now_unix, lang);
            let time_w = if rel_time.is_empty() { 0.0 } else { 56.0 };
            draw_text(
                s.ctx,
                s.dwrite,
                app_label,
                [
                    rr[0] + 10.0,
                    rr[1] + 6.0,
                    (rr[2] - 44.0 - time_w).max(60.0),
                    15.0,
                ],
                10.0,
                600,
                accent,
                false,
                true,
            );
            if !rel_time.is_empty() {
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &rel_time,
                    [dismiss_btn[0] - time_w - 4.0, rr[1] + 6.0, time_w, 15.0],
                    9.6,
                    500,
                    sec,
                    true,
                    false,
                );
            }

            // Title and body
            let title_text = if item.title.trim().is_empty() {
                app_label
            } else {
                item.title.as_str()
            };
            draw_text(
                s.ctx,
                s.dwrite,
                title_text,
                [rr[0] + 10.0, rr[1] + 22.0, rr[2] - 20.0, 17.0],
                11.2,
                600,
                pri,
                false,
                true,
            );
            if !item.body.trim().is_empty() {
                let single_line = item.body.replace(['\r', '\n'], " ");
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &single_line,
                    [rr[0] + 10.0, rr[1] + 40.0, rr[2] - 20.0, 16.0],
                    10.2,
                    400,
                    sec,
                    false,
                    true,
                );
            }
        }
    }

    // Direct Win+N footer button
    let footer_btn = [px, footer_y, pw, footer_h];
    let footer_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, footer_btn));
    let footer_fill = if !snap.access_available {
        [accent[0], accent[1], accent[2], if footer_hov { 0.34 } else { 0.24 }]
    } else {
        surface_fill(input.tokens, if footer_hov { 0.14 } else { 0.08 })
    };
    let footer_border = if !snap.access_available {
        [accent[0], accent[1], accent[2], 0.48]
    } else {
        line
    };
    draw_glass_pill(s.ctx, footer_btn, 10.0, footer_fill, footer_border, 0.8);
    draw_text_centered(
        s.ctx,
        s.dwrite,
        &format!("{} (Win+N)", tr(lang, "notifications.open_center")),
        footer_btn,
        11.0,
        600,
        pri,
    );
    s.hits.push(PopupHit {
        rect: footer_btn,
        kind: PopupHitKind::OpenNativeNotifications,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_relative_time_buckets() {
        assert_eq!(format_relative_time(1000, 1020), "Just now");
        assert_eq!(format_relative_time_localized(1000, 1020, Language::Es), "Ahora");
        assert_eq!(format_relative_time(1000, 1300), "5m");
        assert_eq!(format_relative_time(1000, 8200), "2h");
        assert_eq!(format_relative_time(1000, 200_000), "2d");
        assert_eq!(format_relative_time(0, 1000), "");
    }

    #[test]
    fn formats_unread_badge_counts() {
        assert_eq!(format_unread_badge(0), None);
        assert_eq!(format_unread_badge(1), Some("1".into()));
        assert_eq!(format_unread_badge(99), Some("99".into()));
        assert_eq!(format_unread_badge(120), Some("99+".into()));
    }
}
