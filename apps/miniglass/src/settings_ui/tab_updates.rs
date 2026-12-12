use miniglass_core::i18n::tr;
use miniglass_render::{draw_brand_mark, draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated};
use super::state::{step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_section_label, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let cfg = c.cfg;
    let tokens = c.tokens;
    let accent = c.accent;
    let banner = c.view.banner;
    let vp = c.vp;
    let cx = c.cx;
    let cw = c.cw;
    let dt = c.dt;
    let pri = c.pri;
    let sec = c.sec;
    let soft_group = c.soft_group;
    let card_border = c.card_border;
    let row_divider = c.row_divider;
    let toggle_anim = &mut *c.toggle_anim;
    let any_anim = &mut *c.any_anim;
    let hits = &mut *c.hits;
    let mut cy = c.cy;
    let lang = cfg.language;

    let mode = if miniglass_updater::is_portable_mode() {
        "Portable ZIP"
    } else {
        "Installed (MSI)"
    };
    let hero_r = [cx, cy, cw, 86.0];
    draw_glass_pill(ctx, hero_r, 14.0, soft_group, card_border, 0.75);
    draw_brand_mark(
        ctx,
        [hero_r[0] + 18.0, hero_r[1] + 23.0, 40.0, 40.0],
        accent,
        tokens.specular,
    );
    draw_text(
        ctx,
        dwrite,
        &format!("MiniGlass Desktop  v{}", env!("CARGO_PKG_VERSION")),
        [hero_r[0] + 72.0, hero_r[1] + 18.0, cw - 92.0, 22.0],
        15.5,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        &format!("Distribution: {mode}  -  License: GNU GPL-3.0"),
        [hero_r[0] + 72.0, hero_r[1] + 42.0, cw - 92.0, 18.0],
        12.0,
        500,
        sec,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        "Repository: github.com/jorjanion/MiniGlass",
        [hero_r[0] + 72.0, hero_r[1] + 60.0, cw - 92.0, 16.0],
        11.2,
        400,
        sec,
        false,
        false,
    );
    cy += 104.0;

    draw_section_label(ctx, dwrite, tr(lang, "settings.tab.updates"), cx, cy, cw, sec);
    cy += 22.0;

    let row_h = 46.0;
    draw_glass_pill(ctx, [cx, cy, cw, row_h * 2.0], 14.0, soft_group, card_border, 0.75);

    let r1 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Silent Auto-Update", [r1[0] + 16.0, r1[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let upd_prog = step_toggle(toggle_anim, "upd_enabled", cfg.updater.enabled, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 12.0, 42.0, 22.0], upd_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r1, HitBtn::ToggleUpdater, vp.top, vp.bottom);
    cy += row_h;

    let r2 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Defer Restarts in Fullscreen Games", [r2[0] + 16.0, r2[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let def_prog = step_toggle(toggle_anim, "upd_defer", cfg.updater.defer_in_fullscreen, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 12.0, 42.0, 22.0], def_prog, accent, tokens);
    push_clipped_hit(hits, r2, HitBtn::ToggleDeferFullscreen, vp.top, vp.bottom);
    cy += row_h + 18.0;

    let btn_r = [cx, cy, 212.0, 38.0];
    draw_glass_pill(
        ctx,
        btn_r,
        10.0,
        [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }],
        [accent[0], accent[1], accent[2], 0.36],
        0.8,
    );
    draw_text_centered(ctx, dwrite, tr(lang, "tray.check_updates"), btn_r, 12.8, 600, pri);
    push_clipped_hit(hits, btn_r, HitBtn::CheckUpdatesNow, vp.top, vp.bottom);

    let status_txt = if banner.is_empty() {
        "Updates pause automatically while fullscreen apps run"
    } else {
        banner
    };
    draw_text(
        ctx,
        dwrite,
        status_txt,
        [btn_r[0] + btn_r[2] + 14.0, btn_r[1] + 10.0, cw - btn_r[2] - 14.0, 18.0],
        11.8,
        500,
        sec,
        false,
        false,
    );
    cy += 48.0;

    c.cy = cy;
}
