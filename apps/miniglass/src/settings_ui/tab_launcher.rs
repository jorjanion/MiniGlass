use miniglass_core::config::LauncherHotkeyMode;
use miniglass_core::i18n::tr;
use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated, surface_fill};
use super::state::{pt_in, step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_compact_btn, draw_section_label, draw_value_pill, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let cfg = c.cfg;
    let tokens = c.tokens;
    let accent = c.accent;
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

    draw_section_label(ctx, dwrite, tr(lang, "launcher.title"), cx, cy, cw, sec);
    cy += 22.0;

    let row_h = 44.0;
    draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

    let hotkey_label = match cfg.launcher.hotkey_mode {
        LauncherHotkeyMode::WinKeySolo => "Win Key (Solo)",
        LauncherHotkeyMode::AltSpace => "Alt + Space",
        LauncherHotkeyMode::Both => "Win Key + Alt + Space",
    };
    let r1 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "launcher.hotkey"), [r1[0] + 16.0, r1[1] + 13.0, cw * 0.46, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, r1, hotkey_label, tokens, accent, true);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r1, HitBtn::CycleHotkeyMode, vp.top, vp.bottom);
    cy += row_h;

    let r2 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Open on Cursor Monitor", [r2[0] + 16.0, r2[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let cur_mon_prog = step_toggle(toggle_anim, "launch_cursor_mon", cfg.launcher.open_on_cursor_monitor, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 11.0, 42.0, 22.0], cur_mon_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r2, HitBtn::ToggleCursorMonitor, vp.top, vp.bottom);
    cy += row_h;

    let r3 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "launcher.columns"), [r3[0] + 16.0, r3[1] + 13.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(
        ctx,
        dwrite,
        r3,
        &format!("{} {}", cfg.launcher.columns, tr(lang, "launcher.columns")),
        tokens,
        accent,
        true,
    );
    push_clipped_hit(hits, r3, HitBtn::CycleLaunchpadColumns, vp.top, vp.bottom);
    cy += row_h + 16.0;

    draw_section_label(ctx, dwrite, tr(lang, "common.search"), cx, cy, cw, sec);
    cy += 22.0;

    let search_toggles = [
        (
            "launch_frecency",
            tr(lang, "launcher.frecency"),
            cfg.launcher.enable_frecency,
            HitBtn::ToggleLauncherFrecency,
        ),
        (
            "launch_open_windows",
            tr(lang, "launcher.open_windows"),
            cfg.launcher.enable_open_windows_search,
            HitBtn::ToggleLauncherOpenWindows,
        ),
        (
            "launch_file_search",
            tr(lang, "launcher.file_search"),
            cfg.launcher.enable_file_search,
            HitBtn::ToggleLauncherFileSearch,
        ),
        (
            "launch_clipboard",
            tr(lang, "launcher.clipboard_history"),
            cfg.launcher.enable_clipboard_history,
            HitBtn::ToggleLauncherClipboardHistory,
        ),
        (
            "launch_clipboard_persist",
            tr(lang, "launcher.clipboard_persist"),
            cfg.launcher.persist_clipboard_history,
            HitBtn::ToggleLauncherPersistClipboard,
        ),
        (
            "launch_unit_conv",
            tr(lang, "launcher.unit_converter"),
            cfg.launcher.enable_unit_converter,
            HitBtn::ToggleLauncherUnitConverter,
        ),
        (
            "launch_currency_conv",
            tr(lang, "launcher.currency_converter"),
            cfg.launcher.enable_currency_converter,
            HitBtn::ToggleLauncherCurrencyConverter,
        ),
    ];
    let s_row_h = 42.0;
    draw_glass_pill(
        ctx,
        [cx, cy, cw, search_toggles.len() as f32 * s_row_h],
        14.0,
        soft_group,
        card_border,
        0.75,
    );
    for (idx, (tkey, lbl, on, act)) in search_toggles.iter().enumerate() {
        let r = [cx, cy, cw, s_row_h];
        if pt_in(cursor_dip, r) {
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                10.0,
                surface_fill(tokens, 0.045),
                [0.0; 4],
                0.0,
            );
        }
        draw_text(
            ctx,
            dwrite,
            lbl,
            [r[0] + 16.0, r[1] + 12.0, cw - 92.0, 20.0],
            12.8,
            500,
            pri,
            false,
            false,
        );
        let prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
        draw_toggle_switch_animated(
            ctx,
            [r[0] + cw - 58.0, r[1] + 10.0, 42.0, 22.0],
            prog,
            accent,
            tokens,
        );
        if idx + 1 < search_toggles.len() {
            draw_hairline_h(ctx, cx + 16.0, cy + s_row_h, cw - 32.0, row_divider);
        }
        push_clipped_hit(hits, r, act.clone(), vp.top, vp.bottom);
        cy += s_row_h;
    }
    cy += 16.0;

    draw_section_label(ctx, dwrite, "Launchpad Layout & Tiles", cx, cy, cw, sec);
    cy += 22.0;

    let edit_card = [cx, cy, cw, 92.0];
    draw_glass_pill(ctx, edit_card, 14.0, soft_group, card_border, 0.75);
    draw_text(
        ctx,
        dwrite,
        "Edit Sections & Tiles Directly in Launchpad",
        [edit_card[0] + 16.0, edit_card[1] + 12.0, cw - 32.0, 20.0],
        13.0,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        "Add, rename, reorder, drag-and-drop, or right-click tiles and sections directly inside the Launchpad overlay.",
        [edit_card[0] + 16.0, edit_card[1] + 32.0, cw - 240.0, 36.0],
        11.4,
        400,
        sec,
        false,
        true,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [edit_card[0] + cw - 208.0, edit_card[1] + 30.0, 192.0, 32.0],
        "Open Launchpad in Edit Mode",
        HitBtn::OpenLaunchpadEdit,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 108.0;

    draw_section_label(ctx, dwrite, "Windows Shortcut Pass-Through", cx, cy, cw, sec);
    cy += 22.0;
    let info_r = [cx, cy, cw, 108.0];
    draw_glass_pill(ctx, info_r, 14.0, soft_group, card_border, 0.75);
    draw_text(
        ctx,
        dwrite,
        "Only a standalone Win key press and release toggles Launchpad. System shortcuts pass straight through to Windows untouched:",
        [info_r[0] + 16.0, info_r[1] + 14.0, cw - 32.0, 38.0],
        12.2,
        400,
        sec,
        false,
        true,
    );

    let keycaps = ["Win + E", "Win + R", "Win + Shift + S", "Win + L", "Win + Tab", "Win + 1..9"];
    let mut kx = info_r[0] + 16.0;
    let ky = info_r[1] + 64.0;
    for cap in keycaps {
        let kw = cap.len() as f32 * 6.8 + 18.0;
        if kx + kw > info_r[0] + cw - 12.0 {
            break;
        }
        let kr = [kx, ky, kw, 26.0];
        draw_glass_pill(ctx, kr, 7.0, surface_fill(tokens, 0.08), card_border, 0.75);
        draw_text_centered(ctx, dwrite, cap, kr, 11.0, 600, pri);
        kx += kw + 8.0;
    }
    cy += 118.0;

    draw_section_label(ctx, dwrite, "Spotlight Quick Commands & Prefixes", cx, cy, cw, sec);
    cy += 22.0;
    let qc_r = [cx, cy, cw, 108.0];
    draw_glass_pill(ctx, qc_r, 14.0, soft_group, card_border, 0.75);
    draw_text(
        ctx,
        dwrite,
        "Type these prefixes in Spotlight for emojis, browser bookmarks, timers, to-dos, audio switching, process kill, Color Picker, or Focus Mode:",
        [qc_r[0] + 16.0, qc_r[1] + 12.0, cw - 32.0, 34.0],
        11.8,
        400,
        sec,
        false,
        true,
    );
    let qcmds = ["e: emoji", "b: bookmark", "timer 5m", "todo ...", "audio:", "kill:", "color", "focus"];
    let mut qx = qc_r[0] + 16.0;
    let qy = qc_r[1] + 62.0;
    for cap in qcmds {
        let kw = cap.len() as f32 * 6.5 + 16.0;
        if qx + kw > qc_r[0] + cw - 12.0 {
            break;
        }
        let kr = [qx, qy, kw, 26.0];
        draw_glass_pill(ctx, kr, 7.0, surface_fill(tokens, 0.08), card_border, 0.75);
        draw_text_centered(ctx, dwrite, cap, kr, 10.6, 600, pri);
        qx += kw + 7.0;
    }
    cy += 118.0;

    c.cy = cy;
}
