use miniglass_core::i18n::tr;
use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_toggle_switch_animated, surface_fill};
use super::state::{pt_in, step_toggle, GlassSliderKind, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_glass_opacity_slider_row, draw_section_label, draw_value_pill, push_clipped_hit};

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

    draw_section_label(ctx, dwrite, tr(lang, "context_menu.title"), cx, cy, cw, sec);
    cy += 22.0;
    let row_h = 44.0;
    let tip_h = 34.0;
    draw_glass_pill(
        ctx,
        [cx, cy, cw, row_h * 2.0 + tip_h],
        14.0,
        soft_group,
        card_border,
        0.75,
    );

    let r1 = [cx, cy, cw, row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "context_menu.desktop_enabled"),
        [r1[0] + 16.0, r1[1] + 13.0, cw - 92.0, 20.0],
        13.0,
        500,
        pri,
        false,
        false,
    );
    let cm_on_prog = step_toggle(
        toggle_anim,
        "cm_enabled",
        cfg.context_menu.desktop_enabled,
        dt,
        any_anim,
    );
    draw_toggle_switch_animated(
        ctx,
        [r1[0] + cw - 58.0, r1[1] + 11.0, 42.0, 22.0],
        cm_on_prog,
        accent,
        tokens,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r1, HitBtn::ToggleDesktopContextMenu, vp.top, vp.bottom);
    cy += row_h;

    let r2 = [cx, cy, cw, row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "context_menu.scope"),
        [r2[0] + 16.0, r2[1] + 13.0, cw * 0.48, 20.0],
        13.0,
        500,
        pri,
        false,
        false,
    );
    draw_value_pill(
        ctx,
        dwrite,
        r2,
        cfg.context_menu.scope.display_name(),
        tokens,
        accent,
        true,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r2, HitBtn::CycleContextMenuScope, vp.top, vp.bottom);
    cy += row_h;

    draw_text(
        ctx,
        dwrite,
        "Tip: Hold Shift + Right-Click anywhere to open the classic Windows menu directly.",
        [cx + 16.0, cy + 9.0, cw - 32.0, 18.0],
        11.2,
        400,
        sec,
        false,
        false,
    );
    cy += tip_h + 18.0;

    draw_section_label(ctx, dwrite, tr(lang, "themes.glass_opacity"), cx, cy, cw, sec);
    cy += 22.0;
    let slider_h = 52.0;
    draw_glass_pill(ctx, [cx, cy, cw, slider_h], 14.0, soft_group, card_border, 0.75);
    let (sl_lbl, sl_val, sl_kind) = if cfg.glass.sync_all {
        (
            "Right-Click Menu Opacity (Synced with Master)",
            cfg.glass.master,
            GlassSliderKind::Master,
        )
    } else {
        (
            "Right-Click Menu Opacity",
            cfg.glass.context_menu,
            GlassSliderKind::ContextMenu,
        )
    };
    draw_glass_opacity_slider_row(
        ctx,
        dwrite,
        hits,
        [cx, cy, cw, slider_h],
        sl_lbl,
        sl_val,
        sl_kind,
        tokens,
        accent,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += slider_h + 18.0;

    draw_section_label(ctx, dwrite, "Visible Menu Categories", cx, cy, cw, sec);
    cy += 22.0;
    let cat_rows = [
        (
            "cm_cat_open",
            "Open & Launch Actions",
            "Open, Open With, Run as Administrator, Open in Terminal",
            cfg.context_menu.show_open_section,
            HitBtn::ToggleContextMenuOpen,
        ),
        (
            "cm_cat_clip",
            "Clipboard & Copy Path",
            "Cut, Copy, Paste, Copy Path, Undo, Select All",
            cfg.context_menu.show_clipboard_section,
            HitBtn::ToggleContextMenuClipboard,
        ),
        (
            "cm_cat_arch",
            "Archive & Compression (ZIP)",
            "Extract Here, Extract to Folder, Compress to ZIP",
            cfg.context_menu.show_archive_section,
            HitBtn::ToggleContextMenuArchive,
        ),
        (
            "cm_cat_manage",
            "File & Desktop Management",
            "New Folder/File, Rename, Duplicate, Delete, View, Sort, Properties",
            cfg.context_menu.show_manage_section,
            HitBtn::ToggleContextMenuManage,
        ),
        (
            "cm_cat_window",
            "App Window Controls",
            "Always on Top, Maximize/Restore, Minimize, Center, Close Window",
            cfg.context_menu.show_window_section,
            HitBtn::ToggleContextMenuWindow,
        ),
        (
            "cm_cat_tools",
            "Quick Tools & System Shortcuts",
            "Screenshot, Clipboard History, Terminal, Task Manager, Display Settings",
            cfg.context_menu.show_tools_section,
            HitBtn::ToggleContextMenuTools,
        ),
        (
            "cm_cat_miniglass",
            "MiniGlass Actions & Theme Switcher",
            "Next/Prev Wallpaper, Exclude Wallpaper, Widgets, Themes, Preferences",
            cfg.context_menu.show_miniglass_section,
            HitBtn::ToggleContextMenuMiniGlass,
        ),
        (
            "cm_cat_classic",
            tr(lang, "context_menu.classic_menu"),
            "Show button at bottom of menu to forward click to Windows native menu",
            cfg.context_menu.show_classic_fallback,
            HitBtn::ToggleContextMenuClassicFallback,
        ),
    ];
    let cat_h = 48.0;
    draw_glass_pill(
        ctx,
        [cx, cy, cw, cat_rows.len() as f32 * cat_h],
        14.0,
        soft_group,
        card_border,
        0.75,
    );
    for (idx, (tkey, title, desc, on, btn)) in cat_rows.iter().enumerate() {
        let r = [cx, cy, cw, cat_h];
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
            title,
            [r[0] + 16.0, r[1] + 7.5, cw - 92.0, 18.0],
            12.8,
            600,
            pri,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            desc,
            [r[0] + 16.0, r[1] + 25.5, cw - 92.0, 15.0],
            10.6,
            400,
            sec,
            false,
            false,
        );
        let sw_prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
        draw_toggle_switch_animated(
            ctx,
            [r[0] + cw - 58.0, r[1] + 13.0, 42.0, 22.0],
            sw_prog,
            accent,
            tokens,
        );
        if idx + 1 < cat_rows.len() {
            draw_hairline_h(ctx, cx + 16.0, cy + cat_h, cw - 32.0, row_divider);
        }
        push_clipped_hit(hits, r, btn.clone(), vp.top, vp.bottom);
        cy += cat_h;
    }
    cy += 14.0;

    c.cy = cy;
}
