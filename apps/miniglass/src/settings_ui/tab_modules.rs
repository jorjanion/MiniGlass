use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated, surface_fill};
use super::state::{pt_in, step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_section_label, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let cfg = c.cfg;
    let tokens = c.tokens;
    let accent = c.accent;
    let autostart = c.view.autostart;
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

    draw_section_label(ctx, dwrite, "Active Desktop Surfaces", cx, cy, cw, sec);
    cy += 22.0;

    let items = [
        ("mod_taskbar", "Hide Native Windows Taskbar", cfg.taskbar.hide_native, HitBtn::ToggleTaskbarHide),
        ("mod_dock", "Floating Multi-Monitor Dock", cfg.dock.enabled, HitBtn::ToggleDock),
        ("mod_launcher", "Fullscreen Launcher & Win-Key Hook", cfg.launcher.enabled, HitBtn::ToggleLauncher),
        ("mod_widgets", "Desktop Glass Widgets", cfg.widgets.enabled, HitBtn::ToggleWidgets),
        ("mod_wallpaper", "Wallpaper Shader Manager", cfg.wallpaper.enabled, HitBtn::ToggleWallpaper),
        ("mod_saver", "OLED Animated Screensaver", cfg.screensaver.enabled, HitBtn::ToggleScreensaver),
        ("mod_battery", "Peripheral Batteries Engine", cfg.battery.enabled, HitBtn::ToggleBatteryModule),
        (
            "mod_context_menu",
            "Liquid Glass Right-Click Menu",
            cfg.context_menu.desktop_enabled,
            HitBtn::ToggleDesktopContextMenu,
        ),
    ];
    let row_h = 43.0;
    let group_h = items.len() as f32 * row_h;
    draw_glass_pill(ctx, [cx, cy, cw, group_h], 14.0, soft_group, card_border, 0.75);

    for (idx, (tkey, lbl, on, act)) in items.iter().enumerate() {
        let r = [cx, cy, cw, row_h];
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
            [r[0] + 16.0, r[1] + 12.5, cw - 92.0, 20.0],
            13.0,
            500,
            pri,
            false,
            false,
        );
        let sw_rect = [r[0] + cw - 58.0, r[1] + 10.5, 42.0, 22.0];
        let sw_prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
        draw_toggle_switch_animated(ctx, sw_rect, sw_prog, accent, tokens);
        if idx + 1 < items.len() {
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
        }
        push_clipped_hit(hits, r, act.clone(), vp.top, vp.bottom);
        cy += row_h;
    }

    cy += 16.0;
    draw_section_label(ctx, dwrite, "Startup & Safety Recovery", cx, cy, cw, sec);
    cy += 22.0;
    let auto_r = [cx, cy, cw, 44.0];
    draw_glass_pill(ctx, auto_r, 14.0, soft_group, card_border, 0.75);
    draw_text(
        ctx,
        dwrite,
        "Start MiniGlass with Windows",
        [auto_r[0] + 16.0, auto_r[1] + 13.0, cw - 92.0, 20.0],
        13.0,
        500,
        pri,
        false,
        false,
    );
    let auto_prog = step_toggle(toggle_anim, "mod_autostart", autostart, dt, any_anim);
    draw_toggle_switch_animated(
        ctx,
        [auto_r[0] + cw - 58.0, auto_r[1] + 11.0, 42.0, 22.0],
        auto_prog,
        accent,
        tokens,
    );
    push_clipped_hit(hits, auto_r, HitBtn::ToggleAutostart, vp.top, vp.bottom);
    cy += 56.0;

    let b1 = [cx, cy, (cw - 20.0) * 0.36, 38.0];
    let b2 = [cx + b1[2] + 10.0, cy, (cw - 20.0) * 0.42, 38.0];
    let b3 = [b2[0] + b2[2] + 10.0, cy, (cw - 20.0) * 0.22, 38.0];
    draw_glass_pill(
        ctx,
        b1,
        10.0,
        [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }],
        [accent[0], accent[1], accent[2], 0.36],
        0.8,
    );
    draw_glass_pill(
        ctx,
        b2,
        10.0,
        [0.88, 0.28, 0.34, if tokens.dark { 0.20 } else { 0.14 }],
        [0.92, 0.34, 0.40, 0.36],
        0.8,
    );
    draw_glass_pill(
        ctx,
        b3,
        10.0,
        surface_fill(tokens, 0.08),
        card_border,
        0.8,
    );
    draw_text_centered(ctx, dwrite, "Restore Taskbar", b1, 12.5, 600, pri);
    draw_text_centered(ctx, dwrite, "Restore All Defaults", b2, 12.5, 600, pri);
    draw_text_centered(ctx, dwrite, "Quit", b3, 12.5, 600, pri);
    push_clipped_hit(hits, b1, HitBtn::RestoreTaskbarNow, vp.top, vp.bottom);
    push_clipped_hit(hits, b2, HitBtn::RestoreAllDefaults, vp.top, vp.bottom);
    push_clipped_hit(hits, b3, HitBtn::QuitApp, vp.top, vp.bottom);
    cy += 48.0;

    c.cy = cy;
}
