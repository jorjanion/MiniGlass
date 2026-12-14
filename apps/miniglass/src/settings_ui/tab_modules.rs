use miniglass_core::i18n::tr;
use miniglass_core::tiling::TilingLayout;
use miniglass_core::{resolve_language, Language};
use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated, surface_fill};
use super::state::{
    format_profile_display_name, is_builtin_profile, pt_in, step_toggle, HitBtn, TabDrawCtx,
};
use super::widgets_helpers::{
    draw_compact_btn, draw_section_label, draw_value_pill, push_clipped_hit,
};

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
    let lang = cfg.language;

    draw_section_label(ctx, dwrite, tr(lang, "settings.tab.modules"), cx, cy, cw, sec);
    cy += 22.0;

    let items = [
        ("mod_taskbar", tr(lang, "settings.hide_taskbar"), cfg.taskbar.hide_native, HitBtn::ToggleTaskbarHide),
        ("mod_dock", tr(lang, "dock.title"), cfg.dock.enabled, HitBtn::ToggleDock),
        ("mod_launcher", tr(lang, "launcher.title"), cfg.launcher.enabled, HitBtn::ToggleLauncher),
        ("mod_widgets", tr(lang, "widgets.title"), cfg.widgets.enabled, HitBtn::ToggleWidgets),
        ("mod_wallpaper", tr(lang, "wallpaper.title"), cfg.wallpaper.enabled, HitBtn::ToggleWallpaper),
        ("mod_saver", tr(lang, "screensaver.title"), cfg.screensaver.enabled, HitBtn::ToggleScreensaver),
        ("mod_battery", tr(lang, "widgets.battery"), cfg.battery.enabled, HitBtn::ToggleBatteryModule),
        ("mod_audio_vis", tr(lang, "modules.audio_visualizer"), cfg.enable_audio_visualizer, HitBtn::ToggleAudioVisualizer),
        ("mod_tiling", tr(lang, "modules.tiling"), cfg.tiling.enabled, HitBtn::ToggleTilingEnabled),
        (
            "mod_context_menu",
            tr(lang, "context_menu.desktop_enabled"),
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

    // Language selector (Auto + 10 native languages)
    cy += 16.0;
    let lang_status = if cfg.language == Language::Auto {
        format!("Auto ({})", resolve_language(Language::Auto).display_name())
    } else {
        cfg.language.display_name().to_string()
    };
    draw_section_label(ctx, dwrite, tr(lang, "settings.language"), cx, cy, cw * 0.6, sec);
    draw_text(
        ctx,
        dwrite,
        &lang_status,
        [cx + cw * 0.5, cy, cw * 0.5 - 4.0, 18.0],
        11.2,
        600,
        accent,
        true,
        false,
    );
    cy += 22.0;

    let all_langs = Language::all();
    let lang_cols = 4usize;
    let lang_gap = 8.0;
    let lang_w = (cw - lang_gap * (lang_cols as f32 - 1.0)) / lang_cols as f32;
    let lang_h = 30.0;
    for (i, lang) in all_langs.into_iter().enumerate() {
        let col = i % lang_cols;
        let row = i / lang_cols;
        let lr = [
            cx + col as f32 * (lang_w + lang_gap),
            cy + row as f32 * (lang_h + 6.0),
            lang_w,
            lang_h,
        ];
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            lr,
            lang.display_name(),
            HitBtn::SetLanguage(lang),
            tokens,
            accent,
            cfg.language == lang,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    let lang_rows = all_langs.len().div_ceil(lang_cols);
    cy += lang_rows as f32 * (lang_h + 6.0) + 12.0;

    // Profiles & Backup section
    draw_section_label(
        ctx,
        dwrite,
        &format!("{} ({})", tr(lang, "profiles.title"), c.view.profiles.len()),
        cx,
        cy,
        cw,
        sec,
    );
    cy += 22.0;

    let prof_row_h = 38.0;
    let save_row_h = 44.0;
    let list_h = if c.view.profiles.is_empty() {
        38.0
    } else {
        c.view.profiles.len() as f32 * prof_row_h
    };
    draw_glass_pill(
        ctx,
        [cx, cy, cw, list_h + save_row_h],
        14.0,
        soft_group,
        card_border,
        0.75,
    );

    if c.view.profiles.is_empty() {
        draw_text(
            ctx,
            dwrite,
            "No profiles found yet. Save your current setup below.",
            [cx + 16.0, cy + 10.0, cw - 32.0, 18.0],
            12.0,
            400,
            sec,
            false,
            true,
        );
        draw_hairline_h(ctx, cx + 16.0, cy + 38.0, cw - 32.0, row_divider);
        cy += 38.0;
    } else {
        for slug in c.view.profiles {
            let pr = [cx, cy, cw, prof_row_h];
            let is_active = cfg
                .active_profile
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(slug));
            let builtin = is_builtin_profile(slug);
            if is_active {
                draw_glass_pill(
                    ctx,
                    [pr[0] + 4.0, pr[1] + 3.0, pr[2] - 8.0, pr[3] - 6.0],
                    9.0,
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if tokens.dark { 0.16 } else { 0.12 },
                    ],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
            }
            let disp = format_profile_display_name(slug);
            let title = if builtin {
                format!("{disp} (Preset)")
            } else {
                disp
            };
            draw_text(
                ctx,
                dwrite,
                &title,
                [pr[0] + 16.0, pr[1] + 10.0, cw - 168.0, 18.0],
                12.4,
                if is_active { 600 } else { 500 },
                pri,
                false,
                true,
            );
            let load_x = if builtin {
                pr[0] + cw - 76.0
            } else {
                pr[0] + cw - 138.0
            };
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [load_x, pr[1] + 7.0, 62.0, 24.0],
                if is_active {
                    tr(lang, "profiles.active")
                } else {
                    tr(lang, "profiles.load")
                },
                HitBtn::LoadProfile(slug.clone()),
                tokens,
                accent,
                is_active,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if !builtin {
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    [pr[0] + cw - 70.0, pr[1] + 7.0, 56.0, 24.0],
                    tr(lang, "common.delete"),
                    HitBtn::DeleteProfile(slug.clone()),
                    tokens,
                    accent,
                    false,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            draw_hairline_h(ctx, cx + 16.0, cy + prof_row_h, cw - 32.0, row_divider);
            cy += prof_row_h;
        }
    }

    // Inline Save Current as Profile row
    let name_box = [cx + 14.0, cy + 8.0, (cw - 176.0).max(120.0), 28.0];
    let editing_prof = c.view.editing_profile_name;
    let name_border = if editing_prof {
        [accent[0], accent[1], accent[2], 0.72]
    } else {
        card_border
    };
    draw_glass_pill(
        ctx,
        name_box,
        8.0,
        surface_fill(tokens, if editing_prof { 0.14 } else { 0.06 }),
        name_border,
        if editing_prof { 1.15 } else { 0.7 },
    );
    let prof_placeholder = if editing_prof {
        format!("{}|", c.view.editing_profile_name_buf)
    } else if !c.view.editing_profile_name_buf.is_empty() {
        c.view.editing_profile_name_buf.to_string()
    } else {
        "New profile name...".to_string()
    };
    let prof_txt_col = if editing_prof || !c.view.editing_profile_name_buf.is_empty() {
        pri
    } else {
        sec
    };
    draw_text(
        ctx,
        dwrite,
        &prof_placeholder,
        [name_box[0] + 10.0, name_box[1] + 6.0, name_box[2] - 20.0, 16.0],
        11.6,
        500,
        prof_txt_col,
        false,
        true,
    );
    push_clipped_hit(
        hits,
        name_box,
        HitBtn::StartEditProfileName,
        vp.top,
        vp.bottom,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 150.0, cy + 8.0, 136.0, 28.0],
        tr(lang, "profiles.save_as"),
        HitBtn::SaveCurrentProfile,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += save_row_h + 10.0;

    // Export / Import Config (.toml) buttons
    let io_w = (cw - 10.0) * 0.5;
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx, cy, io_w, 34.0],
        tr(lang, "profiles.export"),
        HitBtn::ExportConfigToml,
        tokens,
        accent,
        false,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + io_w + 10.0, cy, io_w, 34.0],
        tr(lang, "profiles.import"),
        HitBtn::ImportConfigToml,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 48.0;

    // Battery Saver Automation section
    draw_section_label(ctx, dwrite, tr(lang, "automation.battery_saver"), cx, cy, cw, sec);
    cy += 22.0;
    let auto_row_h = 42.0;
    draw_glass_pill(
        ctx,
        [cx, cy, cw, auto_row_h * 4.0],
        14.0,
        soft_group,
        card_border,
        0.75,
    );

    let batt_toggles = [
        (
            "auto_batt_saver",
            tr(lang, "automation.battery_saver"),
            cfg.automation.battery_saver_enabled,
            HitBtn::ToggleAutoBatterySaver,
        ),
        (
            "auto_batt_blur",
            tr(lang, "automation.battery_reduce_blur"),
            cfg.automation.battery_reduce_blur,
            HitBtn::ToggleAutoBatteryReduceBlur,
        ),
        (
            "auto_batt_wp",
            tr(lang, "automation.battery_pause_wallpaper"),
            cfg.automation.battery_pause_wallpaper_rotation,
            HitBtn::ToggleAutoBatteryPauseWallpaper,
        ),
    ];
    for (tkey, lbl, on, act) in batt_toggles {
        let r = [cx, cy, cw, auto_row_h];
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
        let prog = step_toggle(toggle_anim, tkey, on, dt, any_anim);
        draw_toggle_switch_animated(
            ctx,
            [r[0] + cw - 58.0, r[1] + 10.0, 42.0, 22.0],
            prog,
            accent,
            tokens,
        );
        draw_hairline_h(ctx, cx + 16.0, cy + auto_row_h, cw - 32.0, row_divider);
        push_clipped_hit(hits, r, act, vp.top, vp.bottom);
        cy += auto_row_h;
    }

    let btheme_r = [cx, cy, cw, auto_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "automation.battery_target_theme"),
        [btheme_r[0] + 16.0, btheme_r[1] + 12.0, cw * 0.50, 20.0],
        12.8,
        500,
        pri,
        false,
        false,
    );
    let btheme_lbl = cfg
        .automation
        .battery_target_theme
        .map(|t| t.display_name())
        .unwrap_or("None (Keep Current)");
    draw_value_pill(
        ctx,
        dwrite,
        btheme_r,
        btheme_lbl,
        tokens,
        accent,
        cfg.automation.battery_target_theme.is_some(),
    );
    push_clipped_hit(hits, btheme_r, HitBtn::CycleAutoBatteryTheme, vp.top, vp.bottom);
    cy += auto_row_h;

    // Window Tiling section
    cy += 16.0;
    draw_section_label(ctx, dwrite, tr(lang, "tiling.title"), cx, cy, cw, sec);
    cy += 22.0;

    let layouts = TilingLayout::ALL;
    let lay_w = (cw - 24.0) / 4.0;
    for (i, lay) in layouts.into_iter().enumerate() {
        let lr = [cx + i as f32 * (lay_w + 8.0), cy, lay_w, 30.0];
        let lbl = match lay {
            TilingLayout::Halves => tr(lang, "tiling.layout_halves"),
            TilingLayout::Thirds => tr(lang, "tiling.layout_thirds"),
            TilingLayout::Quadrants => tr(lang, "tiling.layout_quadrants"),
            TilingLayout::VerticalSplit => tr(lang, "tiling.layout_vertical"),
        };
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            lr,
            lbl,
            HitBtn::SetTilingLayout(lay),
            tokens,
            accent,
            cfg.tiling.default_layout == lay,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 38.0;

    let tile_row_h = 42.0;
    draw_glass_pill(ctx, [cx, cy, cw, tile_row_h * 2.0], 14.0, soft_group, card_border, 0.75);

    let gap_r = [cx, cy, cw, tile_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "tiling.gap"),
        [gap_r[0] + 16.0, gap_r[1] + 12.0, cw - 170.0, 18.0],
        12.8,
        500,
        pri,
        false,
        false,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 134.0, cy + 9.0, 28.0, 24.0],
        "-",
        HitBtn::AdjustTilingGap(-2),
        tokens,
        accent,
        false,
        cfg.tiling.gap_px <= 0,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    draw_text_centered(
        ctx,
        dwrite,
        &format!("{} px", cfg.tiling.gap_px),
        [cx + cw - 102.0, cy + 9.0, 52.0, 24.0],
        12.0,
        600,
        pri,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 46.0, cy + 9.0, 28.0, 24.0],
        "+",
        HitBtn::AdjustTilingGap(2),
        tokens,
        accent,
        false,
        cfg.tiling.gap_px >= 32,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + tile_row_h, cw - 32.0, row_divider);
    cy += tile_row_h;

    let shift_r = [cx, cy, cw, tile_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "tiling.hint"),
        [shift_r[0] + 16.0, shift_r[1] + 12.0, cw - 92.0, 18.0],
        12.4,
        500,
        pri,
        false,
        true,
    );
    let shift_prog = step_toggle(
        toggle_anim,
        "tiling_shift_drag",
        cfg.tiling.hold_shift_to_tile,
        dt,
        any_anim,
    );
    draw_toggle_switch_animated(
        ctx,
        [shift_r[0] + cw - 58.0, shift_r[1] + 10.0, 42.0, 22.0],
        shift_prog,
        accent,
        tokens,
    );
    push_clipped_hit(hits, shift_r, HitBtn::ToggleTilingShiftDrag, vp.top, vp.bottom);
    cy += tile_row_h;

    // Focus Mode / Pomodoro section
    cy += 16.0;
    draw_section_label(ctx, dwrite, tr(lang, "focus.title"), cx, cy, cw, sec);
    cy += 22.0;
    let focus_row_h = 40.0;
    draw_glass_pill(ctx, [cx, cy, cw, focus_row_h * 4.0], 14.0, soft_group, card_border, 0.75);

    let focus_steppers: [(&str, u32, HitBtn, HitBtn); 3] = [
        (
            tr(lang, "focus.work_minutes"),
            cfg.focus.work_minutes,
            HitBtn::AdjustFocusWorkMin(-5),
            HitBtn::AdjustFocusWorkMin(5),
        ),
        (
            tr(lang, "focus.short_break_minutes"),
            cfg.focus.short_break_minutes,
            HitBtn::AdjustFocusShortBreakMin(-1),
            HitBtn::AdjustFocusShortBreakMin(1),
        ),
        (
            tr(lang, "focus.long_break_minutes"),
            cfg.focus.long_break_minutes,
            HitBtn::AdjustFocusLongBreakMin(-5),
            HitBtn::AdjustFocusLongBreakMin(5),
        ),
    ];
    for (lbl, mins, minus_btn, plus_btn) in focus_steppers {
        draw_text(
            ctx,
            dwrite,
            lbl,
            [cx + 16.0, cy + 11.0, cw - 170.0, 18.0],
            12.6,
            500,
            pri,
            false,
            false,
        );
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            [cx + cw - 134.0, cy + 8.0, 28.0, 24.0],
            "-",
            minus_btn,
            tokens,
            accent,
            false,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &format!("{mins} min"),
            [cx + cw - 102.0, cy + 8.0, 52.0, 24.0],
            11.8,
            600,
            pri,
        );
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            [cx + cw - 46.0, cy + 8.0, 28.0, 24.0],
            "+",
            plus_btn,
            tokens,
            accent,
            false,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
        draw_hairline_h(ctx, cx + 16.0, cy + focus_row_h, cw - 32.0, row_divider);
        cy += focus_row_h;
    }

    let dim_r = [cx, cy, cw, focus_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "focus.dim_widgets"),
        [dim_r[0] + 16.0, dim_r[1] + 11.0, cw - 92.0, 18.0],
        12.6,
        500,
        pri,
        false,
        true,
    );
    let dim_prog = step_toggle(
        toggle_anim,
        "focus_dim_widgets",
        cfg.focus.dim_secondary_widgets,
        dt,
        any_anim,
    );
    draw_toggle_switch_animated(
        ctx,
        [dim_r[0] + cw - 58.0, dim_r[1] + 9.0, 42.0, 22.0],
        dim_prog,
        accent,
        tokens,
    );
    push_clipped_hit(hits, dim_r, HitBtn::ToggleFocusDimWidgets, vp.top, vp.bottom);
    cy += focus_row_h;

    cy += 16.0;
    draw_section_label(ctx, dwrite, "Startup & Safety Recovery", cx, cy, cw, sec);
    cy += 22.0;
    let auto_r = [cx, cy, cw, 44.0];
    draw_glass_pill(ctx, [cx, cy, cw, 88.0], 14.0, soft_group, card_border, 0.75);
    draw_text(
        ctx,
        dwrite,
        tr(lang, "settings.autostart"),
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
    draw_hairline_h(ctx, cx + 16.0, cy + 44.0, cw - 32.0, row_divider);
    push_clipped_hit(hits, auto_r, HitBtn::ToggleAutostart, vp.top, vp.bottom);

    let wiz_r = [cx, cy + 44.0, cw, 44.0];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "onboarding.title"),
        [wiz_r[0] + 16.0, wiz_r[1] + 13.0, cw * 0.50, 20.0],
        13.0,
        500,
        pri,
        false,
        false,
    );
    draw_value_pill(ctx, dwrite, wiz_r, tr(lang, "onboarding.reopen"), tokens, accent, true);
    push_clipped_hit(hits, wiz_r, HitBtn::OpenOnboardingWizard, vp.top, vp.bottom);
    cy += 100.0;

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
    draw_text_centered(ctx, dwrite, tr(lang, "tray.restore_taskbar"), b1, 12.5, 600, pri);
    draw_text_centered(ctx, dwrite, tr(lang, "settings.restore_defaults"), b2, 12.5, 600, pri);
    draw_text_centered(ctx, dwrite, tr(lang, "tray.exit"), b3, 12.5, 600, pri);
    push_clipped_hit(hits, b1, HitBtn::RestoreTaskbarNow, vp.top, vp.bottom);
    push_clipped_hit(hits, b2, HitBtn::RestoreAllDefaults, vp.top, vp.bottom);
    push_clipped_hit(hits, b3, HitBtn::QuitApp, vp.top, vp.bottom);
    cy += 48.0;

    c.cy = cy;
}
