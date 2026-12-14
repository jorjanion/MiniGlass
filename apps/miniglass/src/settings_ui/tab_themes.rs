use miniglass_core::i18n::tr;
use miniglass_core::{glass_presets_for_theme, AccentMode, ThemeId, ThemeScheduleMode, ThemeTokens};
use miniglass_render::{draw_checkbox_icon, draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated, hairline_color, surface_fill};
use super::state::{pt_in, step_toggle, GlassSliderKind, HitBtn, TabDrawCtx};
use super::theme_editor;
use super::widgets_helpers::{draw_compact_btn, draw_glass_opacity_slider_row, draw_section_label, draw_value_pill, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let d2d_factory = c.d2d_factory;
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

    draw_section_label(ctx, dwrite, tr(lang, "themes.preset"), cx, cy, cw, sec);
    cy += 22.0;
    let all_themes = ThemeId::all();
    let row_h = 54.0;
    draw_glass_pill(
        ctx,
        [cx, cy, cw, all_themes.len() as f32 * row_h],
        14.0,
        soft_group,
        card_border,
        0.75,
    );

    for (idx, id) in all_themes.iter().enumerate() {
        let r = [cx, cy, cw, row_h];
        let active = cfg.active_custom_theme.is_none() && cfg.theme == *id;
        if active {
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 4.0, r[2] - 8.0, r[3] - 8.0],
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                [accent[0], accent[1], accent[2], 0.24],
                0.75,
            );
        }
        let t_tok = ThemeTokens::from_preset(*id);
        // Mini material swatch preview card + accent dot
        let sw_box = [r[0] + 14.0, r[1] + 12.0, 38.0, 30.0];
        let sw_fill = if t_tok.oled_pure {
            [0.01, 0.01, 0.01, 0.98]
        } else if t_tok.dark {
            [t_tok.tint[0], t_tok.tint[1], t_tok.tint[2], 0.92]
        } else {
            [0.92, 0.95, 0.99, 0.95]
        };
        draw_glass_pill(
            ctx,
            sw_box,
            8.0,
            sw_fill,
            if t_tok.dark {
                [1.0, 1.0, 1.0, 0.22]
            } else {
                [0.10, 0.14, 0.22, 0.24]
            },
            0.9,
        );
        draw_glass_pill(
            ctx,
            [sw_box[0] + 13.0, sw_box[1] + 9.0, 12.0, 12.0],
            6.0,
            t_tok.default_accent,
            [0.0; 4],
            0.0,
        );

        let desc = match id {
            ThemeId::LiquidGlass => "Refractive translucent glass with directional specular rim",
            ThemeId::FrostedMatte => "Soft diffused blur surface without chromatic refraction",
            ThemeId::OledPure => "True #000000 canvas with low-luminance anti-burn-in borders",
            ThemeId::CrystalLight => "Airy high-clarity light glass tuned for bright desktops",
        };
        draw_text(
            ctx,
            dwrite,
            id.display_name(),
            [r[0] + 64.0, r[1] + 9.5, cw - 110.0, 18.0],
            13.2,
            600,
            pri,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            desc,
            [r[0] + 64.0, r[1] + 28.0, cw - 110.0, 16.0],
            11.2,
            400,
            sec,
            false,
            false,
        );
        draw_checkbox_icon(
            ctx,
            d2d_factory,
            [r[0] + cw - 34.0, r[1] + 18.0, 18.0, 18.0],
            active,
            accent,
            hairline_color(tokens, 0.25),
        );
        if idx + 1 < all_themes.len() {
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
        }
        push_clipped_hit(hits, r, HitBtn::SetTheme(*id), vp.top, vp.bottom);
        cy += row_h;
    }

    // Custom User Themes section
    cy += 18.0;
    draw_section_label(
        ctx,
        dwrite,
        &format!("{} ({})", tr(lang, "themes.custom_themes"), c.view.user_themes.len()),
        cx,
        cy,
        cw * 0.52,
        sec,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 72.0, cy - 4.0, 72.0, 24.0],
        tr(lang, "common.refresh"),
        HitBtn::RefreshUserThemes,
        tokens,
        accent,
        false,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 24.0;

    let action_w = (cw - 10.0) * 0.5;
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx, cy, action_w, 32.0],
        tr(lang, "themes.open_themes_folder"),
        HitBtn::OpenThemesFolder,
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
        [cx + action_w + 10.0, cy, action_w, 32.0],
        tr(lang, "themes.export_theme"),
        HitBtn::SaveCurrentThemeJson,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 40.0;

    if c.view.user_themes.is_empty() {
        let empty_r = [cx, cy, cw, 44.0];
        draw_glass_pill(ctx, empty_r, 12.0, soft_group, card_border, 0.75);
        draw_text(
            ctx,
            dwrite,
            "No custom JSON themes found yet. Save the current theme or drop .json files into the themes folder.",
            [empty_r[0] + 14.0, empty_r[1] + 13.0, cw - 28.0, 18.0],
            11.4,
            400,
            sec,
            false,
            true,
        );
        cy += 52.0;
    } else {
        let ut_row_h = 48.0;
        draw_glass_pill(
            ctx,
            [cx, cy, cw, c.view.user_themes.len() as f32 * ut_row_h],
            14.0,
            soft_group,
            card_border,
            0.75,
        );
        let total_ut = c.view.user_themes.len();
        for (ui, ut) in c.view.user_themes.iter().enumerate() {
            let ur = [cx, cy, cw, ut_row_h];
            let is_active = cfg
                .active_custom_theme
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&ut.id));
            if is_active {
                draw_glass_pill(
                    ctx,
                    [ur[0] + 4.0, ur[1] + 4.0, ur[2] - 8.0, ur[3] - 8.0],
                    10.0,
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if tokens.dark { 0.16 } else { 0.12 },
                    ],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
            } else if pt_in(cursor_dip, ur) {
                draw_glass_pill(
                    ctx,
                    [ur[0] + 4.0, ur[1] + 4.0, ur[2] - 8.0, ur[3] - 8.0],
                    10.0,
                    surface_fill(tokens, 0.045),
                    [0.0; 4],
                    0.0,
                );
            }
            let sw_box = [ur[0] + 14.0, ur[1] + 9.0, 38.0, 30.0];
            let sw_fill = if ut.oled_pure {
                [0.01, 0.01, 0.01, 0.98]
            } else if ut.dark {
                [ut.tint[0], ut.tint[1], ut.tint[2], 0.92]
            } else {
                [
                    ut.tint[0].max(0.84),
                    ut.tint[1].max(0.86),
                    ut.tint[2].max(0.90),
                    0.95,
                ]
            };
            draw_glass_pill(
                ctx,
                sw_box,
                8.0,
                sw_fill,
                if ut.dark {
                    [1.0, 1.0, 1.0, 0.22]
                } else {
                    [0.10, 0.14, 0.22, 0.24]
                },
                0.9,
            );
            draw_glass_pill(
                ctx,
                [sw_box[0] + 13.0, sw_box[1] + 9.0, 12.0, 12.0],
                6.0,
                ut.default_accent,
                [0.0; 4],
                0.0,
            );
            let title = if ut.name.trim().is_empty() {
                ut.id.as_str()
            } else {
                ut.name.as_str()
            };
            let meta = format!(
                "id: {} · {}",
                ut.id,
                if ut.dark { "Dark JSON" } else { "Light JSON" }
            );
            draw_text(
                ctx,
                dwrite,
                title,
                [ur[0] + 64.0, ur[1] + 7.5, cw - 110.0, 18.0],
                12.8,
                600,
                pri,
                false,
                true,
            );
            draw_text(
                ctx,
                dwrite,
                &meta,
                [ur[0] + 64.0, ur[1] + 25.5, cw - 110.0, 15.0],
                10.6,
                400,
                sec,
                false,
                true,
            );
            draw_checkbox_icon(
                ctx,
                d2d_factory,
                [ur[0] + cw - 34.0, ur[1] + 15.0, 18.0, 18.0],
                is_active,
                accent,
                hairline_color(tokens, 0.25),
            );
            if ui + 1 < total_ut {
                draw_hairline_h(ctx, cx + 16.0, cy + ut_row_h, cw - 32.0, row_divider);
            }
            push_clipped_hit(
                hits,
                ur,
                HitBtn::SelectCustomTheme(ut.id.clone()),
                vp.top,
                vp.bottom,
            );
            cy += ut_row_h;
        }
        cy += 6.0;
    }

    cy += 14.0;
    draw_section_label(ctx, dwrite, tr(lang, "themes.accent_mode"), cx, cy, cw, sec);
    cy += 22.0;
    let seg_w = (cw - 10.0) * 0.5;
    let m1 = [cx, cy, seg_w, 36.0];
    let m2 = [cx + seg_w + 10.0, cy, seg_w, 36.0];
    let adapt_on = cfg.accent_mode == AccentMode::AdaptiveWallpaper;
    draw_glass_pill(
        ctx,
        m1,
        10.0,
        if adapt_on {
            [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }]
        } else {
            soft_group
        },
        if adapt_on { [accent[0], accent[1], accent[2], 0.36] } else { card_border },
        0.8,
    );
    draw_glass_pill(
        ctx,
        m2,
        10.0,
        if !adapt_on {
            [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }]
        } else {
            soft_group
        },
        if !adapt_on { [accent[0], accent[1], accent[2], 0.36] } else { card_border },
        0.8,
    );
    draw_text_centered(ctx, dwrite, tr(lang, "themes.accent_adaptive"), m1, 12.5, 600, pri);
    draw_text_centered(ctx, dwrite, tr(lang, "themes.accent_manual"), m2, 12.5, 600, pri);
    push_clipped_hit(hits, m1, HitBtn::SetAccentMode(AccentMode::AdaptiveWallpaper), vp.top, vp.bottom);
    push_clipped_hit(hits, m2, HitBtn::SetAccentMode(AccentMode::Manual), vp.top, vp.bottom);
    cy += 48.0;

    let swatches = ["#6BB8FF", "#9C7CFF", "#FF6B9C", "#4ADE80", "#FBBF24", "#F87171"];
    for (i, hex) in swatches.iter().enumerate() {
        let sr = [cx + i as f32 * 46.0, cy, 34.0, 34.0];
        let rgba = miniglass_core::Rgba::from_hex(hex).unwrap().to_array();
        let is_sel = cfg.accent_mode == AccentMode::Manual
            && cfg.manual_accent_hex.eq_ignore_ascii_case(hex);
        draw_glass_pill(
            ctx,
            sr,
            17.0,
            rgba,
            if is_sel { pri } else { hairline_color(tokens, 0.18) },
            if is_sel { 2.2 } else { 0.8 },
        );
        if is_sel {
            draw_glass_pill(
                ctx,
                [sr[0] + 12.0, sr[1] + 12.0, 10.0, 10.0],
                5.0,
                [1.0, 1.0, 1.0, 0.94],
                [0.0; 4],
                0.0,
            );
        }
        push_clipped_hit(hits, sr, HitBtn::SetManualAccent((*hex).into()), vp.top, vp.bottom);
    }
    let badge_txt = if adapt_on {
        "Source: Wallpaper Palette".to_string()
    } else {
        format!("Manual: {}", cfg.manual_accent_hex.to_uppercase())
    };
    let badge_r = [cx + cw - 196.0, cy + 3.0, 196.0, 28.0];
    draw_glass_pill(ctx, badge_r, 9.0, soft_group, card_border, 0.75);
    draw_text_centered(ctx, dwrite, &badge_txt, badge_r, 11.5, 600, sec);
    cy += 48.0;

    draw_section_label(
        ctx,
        dwrite,
        &format!("Glass Presets for {}", cfg.theme.display_name()),
        cx,
        cy,
        cw,
        sec,
    );
    cy += 22.0;

    let presets = glass_presets_for_theme(cfg.theme);
    let pw = (cw - 16.0) / 3.0;
    let ph = 74.0;
    for (i, preset) in presets.iter().enumerate() {
        let pr = [cx + i as f32 * (pw + 8.0), cy, pw, ph];
        let active = preset.matches(&cfg.glass);
        let hovered = pt_in(cursor_dip, pr);
        let fill = if active {
            [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }]
        } else if hovered {
            surface_fill(tokens, 0.10)
        } else {
            soft_group
        };
        let border = if active {
            [accent[0], accent[1], accent[2], 0.48]
        } else {
            card_border
        };
        draw_glass_pill(ctx, pr, 12.0, fill, border, if active { 1.1 } else { 0.75 });
        draw_text(
            ctx,
            dwrite,
            preset.name,
            [pr[0] + 12.0, pr[1] + 9.0, pw - 24.0, 18.0],
            12.4,
            600,
            pri,
            false,
            true,
        );
        draw_text(
            ctx,
            dwrite,
            preset.subtitle,
            [pr[0] + 12.0, pr[1] + 27.0, pw - 24.0, 15.0],
            10.2,
            400,
            sec,
            false,
            true,
        );
        let stats_lbl = format!(
            "Dock {:.0}% · UI {:.0}%",
            preset.dock * 100.0,
            preset.launcher * 100.0
        );
        let pill_r = [pr[0] + 10.0, pr[1] + 46.0, pw - 20.0, 20.0];
        draw_glass_pill(
            ctx,
            pill_r,
            6.0,
            surface_fill(tokens, if active { 0.12 } else { 0.06 }),
            [0.0; 4],
            0.0,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &stats_lbl,
            pill_r,
            10.2,
            600,
            if active { pri } else { sec },
        );
        push_clipped_hit(hits, pr, HitBtn::ApplyThemeGlassPreset(i), vp.top, vp.bottom);
    }
    cy += ph + 16.0;

    draw_section_label(ctx, dwrite, tr(lang, "themes.glass_opacity"), cx, cy, cw, sec);
    cy += 22.0;

    let toggle_h = 48.0;
    let slider_h = 50.0;
    let slider_specs: Vec<(&str, f32, GlassSliderKind)> = if cfg.glass.sync_all {
        vec![(
            tr(lang, "themes.glass_opacity"),
            cfg.glass.master,
            GlassSliderKind::Master,
        )]
    } else {
        vec![
            (tr(lang, "dock.title"), cfg.glass.dock, GlassSliderKind::Dock),
            (tr(lang, "widgets.title"), cfg.glass.widgets, GlassSliderKind::Widgets),
            (
                tr(lang, "launcher.title"),
                cfg.glass.launcher,
                GlassSliderKind::Launcher,
            ),
            (
                "Tray & Dock Popups",
                cfg.glass.popups,
                GlassSliderKind::Popups,
            ),
            (
                tr(lang, "context_menu.title"),
                cfg.glass.context_menu,
                GlassSliderKind::ContextMenu,
            ),
            (tr(lang, "settings.title"), cfg.glass.settings, GlassSliderKind::Settings),
        ]
    };
    let card_h = toggle_h + slider_specs.len() as f32 * slider_h;
    draw_glass_pill(ctx, [cx, cy, cw, card_h], 14.0, soft_group, card_border, 0.75);

    let sync_r = [cx, cy, cw, toggle_h];
    if pt_in(cursor_dip, sync_r) {
        draw_glass_pill(
            ctx,
            [sync_r[0] + 4.0, sync_r[1] + 3.0, sync_r[2] - 8.0, sync_r[3] - 6.0],
            10.0,
            surface_fill(tokens, 0.045),
            [0.0; 4],
            0.0,
        );
    }
    draw_text(
        ctx,
        dwrite,
        tr(lang, "themes.sync_all_surfaces"),
        [sync_r[0] + 16.0, sync_r[1] + 7.5, cw - 92.0, 18.0],
        12.8,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        "Share one master glass opacity across Dock, Widgets, Launcher, and Popups",
        [sync_r[0] + 16.0, sync_r[1] + 25.5, cw - 92.0, 15.0],
        10.6,
        400,
        sec,
        false,
        false,
    );
    let sw_anim = step_toggle(toggle_anim, "glass_sync_all", cfg.glass.sync_all, dt, any_anim);
    draw_toggle_switch_animated(
        ctx,
        [sync_r[0] + cw - 58.0, sync_r[1] + 13.0, 42.0, 22.0],
        sw_anim,
        accent,
        tokens,
    );
    push_clipped_hit(hits, sync_r, HitBtn::ToggleGlassSyncAll, vp.top, vp.bottom);
    cy += toggle_h;

    for (label, val, kind) in &slider_specs {
        draw_hairline_h(ctx, cx + 16.0, cy, cw - 32.0, row_divider);
        let s_rect = [cx, cy, cw, slider_h];
        draw_glass_opacity_slider_row(
            ctx,
            dwrite,
            hits,
            s_rect,
            label,
            *val,
            *kind,
            tokens,
            accent,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
        cy += slider_h;
    }
    cy += 16.0;

    // Live Refraction (DXGI Desktop Duplication) card
    let refr_r = [cx, cy, cw, 54.0];
    draw_glass_pill(ctx, refr_r, 14.0, soft_group, card_border, 0.75);
    if pt_in(cursor_dip, refr_r) {
        draw_glass_pill(
            ctx,
            [refr_r[0] + 4.0, refr_r[1] + 3.0, refr_r[2] - 8.0, refr_r[3] - 6.0],
            10.0,
            surface_fill(tokens, 0.045),
            [0.0; 4],
            0.0,
        );
    }
    draw_text(
        ctx,
        dwrite,
        tr(lang, "themes.live_refraction"),
        [refr_r[0] + 16.0, refr_r[1] + 9.0, cw - 92.0, 18.0],
        12.8,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        tr(lang, "themes.live_refraction_hint"),
        [refr_r[0] + 16.0, refr_r[1] + 28.0, cw - 92.0, 16.0],
        10.6,
        400,
        sec,
        false,
        true,
    );
    let refr_prog = step_toggle(
        toggle_anim,
        "live_refraction",
        cfg.live_refraction_enabled,
        dt,
        any_anim,
    );
    draw_toggle_switch_animated(
        ctx,
        [refr_r[0] + cw - 58.0, refr_r[1] + 16.0, 42.0, 22.0],
        refr_prog,
        accent,
        tokens,
    );
    push_clipped_hit(hits, refr_r, HitBtn::ToggleLiveRefraction, vp.top, vp.bottom);
    cy += 70.0;

    // Visual Theme Editor
    let editor_state = c.view.theme_editor;
    c.cy = cy;
    theme_editor::draw_section(c, editor_state);
    cy = c.cy;
    let hits = &mut *c.hits;

    // Theme Schedule & Automation section
    draw_section_label(ctx, dwrite, tr(lang, "automation.theme_schedule"), cx, cy, cw, sec);
    cy += 22.0;

    let modes = ThemeScheduleMode::all();
    let mode_w = (cw - 16.0) / 3.0;
    for (i, mode) in modes.into_iter().enumerate() {
        let mr = [cx + i as f32 * (mode_w + 8.0), cy, mode_w, 34.0];
        let mode_lbl = match mode {
            ThemeScheduleMode::Manual => tr(lang, "automation.schedule_manual"),
            ThemeScheduleMode::SyncWindows => tr(lang, "automation.schedule_sync_windows"),
            ThemeScheduleMode::TimeOfDay => tr(lang, "automation.schedule_time_of_day"),
        };
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            mr,
            mode_lbl,
            HitBtn::SetThemeScheduleMode(mode),
            tokens,
            accent,
            cfg.automation.theme_schedule_mode == mode,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 42.0;

    let sched_row_h = 42.0;
    draw_glass_pill(
        ctx,
        [cx, cy, cw, sched_row_h * 4.0],
        14.0,
        soft_group,
        card_border,
        0.75,
    );

    let day_r = [cx, cy, cw, sched_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "automation.day_theme"),
        [day_r[0] + 16.0, day_r[1] + 12.0, cw * 0.52, 18.0],
        12.8,
        500,
        pri,
        false,
        false,
    );
    draw_value_pill(
        ctx,
        dwrite,
        day_r,
        cfg.automation.day_theme.display_name(),
        tokens,
        accent,
        cfg.automation.theme_schedule_mode != ThemeScheduleMode::Manual,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + sched_row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, day_r, HitBtn::CycleScheduleDayTheme, vp.top, vp.bottom);
    cy += sched_row_h;

    let night_r = [cx, cy, cw, sched_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "automation.night_theme"),
        [night_r[0] + 16.0, night_r[1] + 12.0, cw * 0.52, 18.0],
        12.8,
        500,
        pri,
        false,
        false,
    );
    draw_value_pill(
        ctx,
        dwrite,
        night_r,
        cfg.automation.night_theme.display_name(),
        tokens,
        accent,
        cfg.automation.theme_schedule_mode != ThemeScheduleMode::Manual,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + sched_row_h, cw - 32.0, row_divider);
    push_clipped_hit(
        hits,
        night_r,
        HitBtn::CycleScheduleNightTheme,
        vp.top,
        vp.bottom,
    );
    cy += sched_row_h;

    let day_hr = [cx, cy, cw, sched_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "automation.day_start_hour"),
        [day_hr[0] + 16.0, day_hr[1] + 12.0, cw - 170.0, 18.0],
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
        HitBtn::AdjustScheduleDayHour(-1),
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
        &format!("{:02}:00", cfg.automation.day_start_hour % 24),
        [cx + cw - 102.0, cy + 9.0, 52.0, 24.0],
        12.2,
        600,
        pri,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 46.0, cy + 9.0, 28.0, 24.0],
        "+",
        HitBtn::AdjustScheduleDayHour(1),
        tokens,
        accent,
        false,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + sched_row_h, cw - 32.0, row_divider);
    cy += sched_row_h;

    let night_hr = [cx, cy, cw, sched_row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "automation.night_start_hour"),
        [night_hr[0] + 16.0, night_hr[1] + 12.0, cw - 170.0, 18.0],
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
        HitBtn::AdjustScheduleNightHour(-1),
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
        &format!("{:02}:00", cfg.automation.night_start_hour % 24),
        [cx + cw - 102.0, cy + 9.0, 52.0, 24.0],
        12.2,
        600,
        pri,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 46.0, cy + 9.0, 28.0, 24.0],
        "+",
        HitBtn::AdjustScheduleNightHour(1),
        tokens,
        accent,
        false,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += sched_row_h + 14.0;

    c.cy = cy;
}
