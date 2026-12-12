use miniglass_core::i18n::{tr, Language};
use miniglass_core::{current_windows_username, PowerAction};
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_power_action_icon, draw_text, draw_text_centered,
    hairline_color, surface_fill, PowerGlyph,
};

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

fn power_glyph_for(action: PowerAction) -> PowerGlyph {
    match action {
        PowerAction::Lock => PowerGlyph::Lock,
        PowerAction::SwitchUser => PowerGlyph::SwitchUser,
        PowerAction::SignOut => PowerGlyph::SignOut,
        PowerAction::Sleep => PowerGlyph::Sleep,
        PowerAction::Restart => PowerGlyph::Restart,
        PowerAction::ShutDown => PowerGlyph::Power,
    }
}

fn power_label(lang: Language, action: PowerAction) -> &'static str {
    match action {
        PowerAction::Lock => tr(lang, "power.lock"),
        PowerAction::SwitchUser => tr(lang, "power.switch_user"),
        PowerAction::SignOut => tr(lang, "power.sign_out"),
        PowerAction::Sleep => tr(lang, "power.sleep"),
        PowerAction::Restart => tr(lang, "power.restart"),
        PowerAction::ShutDown => tr(lang, "power.shutdown"),
    }
}

pub(super) fn draw_power_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    pending_confirm: Option<PowerAction>,
) {
    let lang = input.cfg.language;
    let (px, py, pw, _ph) = draw_popup_header(s, input.tokens, tr(lang, "power.shutdown"), None);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    *s.max_scroll_y = 0.0;
    *s.scroll_y = 0.0;

    let username = current_windows_username();
    draw_text(
        s.ctx,
        s.dwrite,
        &username,
        [px + pw - 110.0, py - 24.0, 110.0, 18.0],
        10.2,
        500,
        sec,
        true,
        false,
    );

    let actions = PowerAction::all();
    let row_h = 38.0;
    let gap = 5.0;
    let mut cy = py + 2.0;

    for (idx, action) in actions.iter().copied().enumerate() {
        if idx == 3 {
            draw_hairline_h(s.ctx, px + 4.0, cy + 3.0, pw - 8.0, line);
            cy += 11.0;
        }
        let rr = [px, cy, pw, row_h];
        let is_confirming = pending_confirm == Some(action);
        let hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, rr));

        if is_confirming {
            let warn = if action.is_destructive() {
                [0.96, 0.40, 0.44, 1.0]
            } else {
                accent
            };
            draw_glass_pill(
                s.ctx,
                rr,
                10.0,
                [warn[0], warn[1], warn[2], 0.18],
                [warn[0], warn[1], warn[2], 0.42],
                0.85,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{}?", power_label(lang, action)),
                [rr[0] + 10.0, rr[1] + 9.0, pw - 130.0, 20.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            let ok_r = [rr[0] + pw - 118.0, rr[1] + 7.0, 58.0, 24.0];
            let ok_hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, ok_r));
            draw_glass_pill(
                s.ctx,
                ok_r,
                7.0,
                [warn[0], warn[1], warn[2], if ok_hov { 0.42 } else { 0.28 }],
                [warn[0], warn[1], warn[2], 0.55],
                0.75,
            );
            draw_text_centered(s.ctx, s.dwrite, tr(lang, "common.confirm"), ok_r, 9.6, 600, pri);
            s.hits.push(PopupHit {
                rect: ok_r,
                kind: PopupHitKind::PowerAction(action),
            });

            let cancel_r = [rr[0] + pw - 56.0, rr[1] + 7.0, 50.0, 24.0];
            let c_hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, cancel_r));
            draw_glass_pill(
                s.ctx,
                cancel_r,
                7.0,
                surface_fill(input.tokens, if c_hov { 0.16 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(s.ctx, s.dwrite, tr(lang, "common.cancel"), cancel_r, 9.5, 500, sec);
            s.hits.push(PopupHit {
                rect: cancel_r,
                kind: PopupHitKind::CancelPowerConfirm,
            });
        } else {
            let icon_col = if action.is_destructive() && hov {
                [0.98, 0.46, 0.48, 0.98]
            } else if hov {
                accent
            } else {
                pri
            };
            draw_glass_pill(
                s.ctx,
                rr,
                10.0,
                surface_fill(input.tokens, if hov { 0.14 } else { 0.06 }),
                if hov {
                    hairline_color(input.tokens, 0.22)
                } else {
                    line
                },
                0.75,
            );
            draw_power_action_icon(
                s.ctx,
                s.d2d_factory,
                [rr[0] + 10.0, rr[1] + 9.0, 20.0, 20.0],
                power_glyph_for(action),
                icon_col,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                power_label(lang, action),
                [rr[0] + 38.0, rr[1] + 5.0, pw - 48.0, 15.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                action.subtitle(),
                [rr[0] + 38.0, rr[1] + 20.0, pw - 48.0, 13.0],
                9.2,
                400,
                sec,
                false,
                false,
            );
            s.hits.push(PopupHit {
                rect: rr,
                kind: PopupHitKind::PowerAction(action),
            });
        }
        cy += row_h + gap;
    }
}
