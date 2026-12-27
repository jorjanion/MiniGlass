use miniglass_core::i18n::{tr, Language};
use miniglass_core::WidgetKind;
use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated};
use super::state::{step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_compact_btn, draw_section_label, draw_value_pill, draw_widget_kind_icon, push_clipped_hit};

pub(crate) fn localized_widget_kind_name(kind: WidgetKind, lang: Language) -> &'static str {
    match kind {
        WidgetKind::MediaPlayer => tr(lang, "widgets.media_player"),
        WidgetKind::ClockCalendar => tr(lang, "widgets.clock_calendar"),
        WidgetKind::TodoNotes => tr(lang, "widgets.todo_notes"),
        WidgetKind::Calculator => tr(lang, "widgets.calculator"),
        WidgetKind::AlarmStopwatch => tr(lang, "widgets.alarm_stopwatch"),
        WidgetKind::SystemMonitor => tr(lang, "widgets.system_monitor"),
        WidgetKind::Battery => tr(lang, "widgets.battery"),
    }
}

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let d2d_factory = c.d2d_factory;
    let cfg = c.cfg;
    let tokens = c.tokens;
    let accent = c.accent;
    let view = c.view;
    let cursor_dip = c.view.cursor_dip;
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

    draw_section_label(ctx, dwrite, tr(lang, "widgets.title"), cx, cy, cw, sec);
    cy += 22.0;

    let row_h = 44.0;
    draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

    let r1 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "widgets.edit_mode"), [r1[0] + 16.0, r1[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let w_edit_prog = step_toggle(toggle_anim, "w_edit", cfg.widgets.edit_mode, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 11.0, 42.0, 22.0], w_edit_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r1, HitBtn::ToggleWidgetEdit, vp.top, vp.bottom);
    cy += row_h;

    let r2 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "widgets.snap_to_grid"), [r2[0] + 16.0, r2[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let w_snap_prog = step_toggle(toggle_anim, "w_snap", cfg.widgets.snap_enabled, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 11.0, 42.0, 22.0], w_snap_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r2, HitBtn::ToggleWidgetSnap, vp.top, vp.bottom);
    cy += row_h;

    let r3 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Grid Snap Size", [r3[0] + 16.0, r3[1] + 13.0, cw * 0.5, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, r3, &format!("{} px", cfg.widgets.grid_size), tokens, accent, true);
    push_clipped_hit(hits, r3, HitBtn::CycleGridSize, vp.top, vp.bottom);
    cy += row_h + 18.0;

    draw_section_label(ctx, dwrite, tr(lang, "widgets.add_widget"), cx, cy, cw * 0.6, sec);
    let active_cnt = cfg.widgets.instances.iter().filter(|w| w.visible).count();
    draw_text(
        ctx,
        dwrite,
        &format!("{active_cnt} active"),
        [cx + cw * 0.6, cy, cw * 0.4 - 4.0, 18.0],
        11.5,
        600,
        accent,
        true,
        false,
    );
    cy += 22.0;

    let kinds = [
        WidgetKind::MediaPlayer,
        WidgetKind::ClockCalendar,
        WidgetKind::TodoNotes,
        WidgetKind::Calculator,
        WidgetKind::AlarmStopwatch,
        WidgetKind::SystemMonitor,
        WidgetKind::Battery,
    ];
    let bw = (cw - 12.0) * 0.5;
    for (i, k) in kinds.iter().enumerate() {
        let col = i % 2;
        let row = i / 2;
        let r = [cx + col as f32 * (bw + 12.0), cy + row as f32 * 58.0, bw, 48.0];
        draw_glass_pill(ctx, r, 12.0, soft_group, card_border, 0.75);
        let icon_box = [r[0] + 10.0, r[1] + 10.0, 28.0, 28.0];
        draw_glass_pill(
            ctx,
            icon_box,
            8.0,
            [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.14 }],
            [accent[0], accent[1], accent[2], 0.28],
            0.75,
        );
        draw_widget_kind_icon(
            ctx,
            d2d_factory,
            *k,
            [icon_box[0] + 4.0, icon_box[1] + 4.0, 20.0, 20.0],
            if tokens.dark { pri } else { accent },
        );
        draw_text(
            ctx,
            dwrite,
            localized_widget_kind_name(*k, lang),
            [icon_box[0] + 38.0, r[1] + 15.0, r[2] - 102.0, 18.0],
            12.6,
            600,
            pri,
            false,
            true,
        );
        let add_pill = [r[0] + r[2] - 54.0, r[1] + 12.0, 44.0, 24.0];
        draw_glass_pill(
            ctx,
            add_pill,
            7.0,
            [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.15 }],
            [accent[0], accent[1], accent[2], 0.32],
            0.75,
        );
        draw_text_centered(ctx, dwrite, &format!("+ {}", tr(lang, "common.add")), add_pill, 10.6, 600, pri);
        push_clipped_hit(hits, r, HitBtn::AddWidget(*k), vp.top, vp.bottom);
    }
    cy += kinds.len().div_ceil(2) as f32 * 58.0 + 8.0;

    if !cfg.widgets.instances.is_empty() {
        draw_section_label(ctx, dwrite, "Configured Desktop Widgets", cx, cy, cw, sec);
        cy += 22.0;
        let w_row_h = 38.0;
        draw_glass_pill(
            ctx,
            [cx, cy, cw, cfg.widgets.instances.len() as f32 * w_row_h],
            14.0,
            soft_group,
            card_border,
            0.75,
        );
        let total_inst = cfg.widgets.instances.len();
        for (wi, inst) in cfg.widgets.instances.iter().enumerate() {
            let wr = [cx, cy, cw, w_row_h];
            if view.highlighted_desktop_widget_id == Some(inst.id.as_str()) {
                draw_glass_pill(
                    ctx,
                    [wr[0] + 4.0, wr[1] + 3.0, wr[2] - 8.0, wr[3] - 6.0],
                    9.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                    [accent[0], accent[1], accent[2], 0.30],
                    0.75,
                );
            }
            let mon_lbl = if inst.monitor_id.is_empty() {
                "Primary"
            } else {
                inst.monitor_id.as_str()
            };
            let lbl = format!(
                "{} ({} - {}x{})",
                localized_widget_kind_name(inst.kind, lang),
                mon_lbl,
                inst.width,
                inst.height
            );
            draw_text(
                ctx,
                dwrite,
                &lbl,
                [wr[0] + 16.0, wr[1] + 10.0, cw - 134.0, 18.0],
                12.2,
                500,
                if inst.visible { pri } else { sec },
                false,
                false,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [wr[0] + cw - 114.0, wr[1] + 7.0, 46.0, 24.0],
                if inst.visible { "Shown" } else { "Hidden" },
                HitBtn::ToggleDesktopWidgetVisible { id: inst.id.clone() },
                tokens,
                accent,
                inst.visible,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [wr[0] + cw - 62.0, wr[1] + 7.0, 48.0, 24.0],
                tr(lang, "common.delete"),
                HitBtn::RemoveDesktopWidget { id: inst.id.clone() },
                tokens,
                accent,
                false,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if wi + 1 < total_inst {
                draw_hairline_h(ctx, cx + 16.0, cy + w_row_h, cw - 32.0, row_divider);
            }
            cy += w_row_h;
        }
        cy += 12.0;
    }

    c.cy = cy;
}
