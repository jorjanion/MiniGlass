use miniglass_core::i18n::tr;
use miniglass_core::{DockPosition, DockVisibilityMode, DockWidgetConfig, DockWidgetKind, DockZone};
use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, draw_toggle_switch_animated, draw_widget_icon, surface_fill};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;
use super::state::{active_dock_monitor_cfg, consensus_position, consensus_visibility, pt_in, step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_compact_btn, draw_monitor_icon, draw_section_label, draw_value_pill, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let cfg = c.cfg;
    let monitors = c.monitors;
    let tokens = c.tokens;
    let accent = c.accent;
    let view = c.view;
    let sel_mon = c.view.sel_mon;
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

    draw_section_label(ctx, dwrite, "Display Target", cx, cy, cw, sec);
    cy += 22.0;
    let row_m = 34.0;
    let total_rows = 1 + monitors.len();
    draw_glass_pill(
        ctx,
        [cx, cy, cw, total_rows as f32 * row_m],
        14.0,
        soft_group,
        card_border,
        0.75,
    );

    // Global "All Monitors" row
    let all_r = [cx, cy, cw, row_m];
    let all_sel = sel_mon.is_none();
    if all_sel {
        draw_glass_pill(
            ctx,
            [all_r[0] + 4.0, all_r[1] + 3.0, all_r[2] - 8.0, all_r[3] - 6.0],
            9.0,
            [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.12 }],
            [accent[0], accent[1], accent[2], 0.28],
            0.75,
        );
    } else if pt_in(cursor_dip, all_r) {
        draw_glass_pill(
            ctx,
            [all_r[0] + 4.0, all_r[1] + 3.0, all_r[2] - 8.0, all_r[3] - 6.0],
            9.0,
            surface_fill(tokens, 0.045),
            [0.0; 4],
            0.0,
        );
    }
    draw_widget_icon(
        ctx,
        [all_r[0] + 14.0, all_r[1] + 8.0, 18.0, 18.0],
        if all_sel { accent } else { sec },
    );
    let all_desc = format!(
        "All Monitors - Apply changes across {} displays",
        monitors.len().max(1)
    );
    draw_text(
        ctx,
        dwrite,
        &all_desc,
        [all_r[0] + 42.0, all_r[1] + 8.0, cw - 126.0, 18.0],
        12.5,
        if all_sel { 600 } else { 500 },
        pri,
        false,
        false,
    );
    let gp = [all_r[0] + cw - 78.0, all_r[1] + 6.0, 64.0, 22.0];
    draw_glass_pill(
        ctx,
        gp,
        7.0,
        [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }],
        [accent[0], accent[1], accent[2], 0.32],
        0.75,
    );
    draw_text_centered(ctx, dwrite, "Global", gp, 10.6, 600, pri);
    if !monitors.is_empty() {
        draw_hairline_h(ctx, cx + 16.0, cy + row_m, cw - 32.0, row_divider);
    }
    push_clipped_hit(hits, all_r, HitBtn::SelectAllMonitors, vp.top, vp.bottom);
    cy += row_m;

    for (i, m) in monitors.iter().enumerate() {
        let r = [cx, cy, cw, row_m];
        let sel = sel_mon == Some(i);
        if sel {
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                9.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.12 }],
                [accent[0], accent[1], accent[2], 0.28],
                0.75,
            );
        } else if pt_in(cursor_dip, r) {
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                9.0,
                surface_fill(tokens, 0.045),
                [0.0; 4],
                0.0,
            );
        }
        draw_monitor_icon(
            ctx,
            [r[0] + 14.0, r[1] + 8.0, 18.0, 18.0],
            m.is_portrait,
            if sel { accent } else { sec },
        );
        let orient = if m.is_portrait { "Portrait" } else { "Landscape" };
        let desc = format!(
            "{} - {}x{} @ {}Hz ({:.0}% {})",
            m.id,
            m.width,
            m.height,
            m.refresh_hz,
            m.scale_factor * 100.0,
            orient,
        );
        let badge_reserve = if m.is_primary { 90.0 } else { 20.0 };
        draw_text(
            ctx,
            dwrite,
            &desc,
            [r[0] + 42.0, r[1] + 8.0, cw - 42.0 - badge_reserve, 18.0],
            12.5,
            if sel { 600 } else { 500 },
            pri,
            false,
            false,
        );
        if m.is_primary {
            let pr = [r[0] + cw - 78.0, r[1] + 6.0, 64.0, 22.0];
            draw_glass_pill(
                ctx,
                pr,
                7.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.14 }],
                [accent[0], accent[1], accent[2], 0.34],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "Primary", pr, 10.6, 600, pri);
        }
        if i + 1 < monitors.len() {
            draw_hairline_h(ctx, cx + 16.0, cy + row_m, cw - 32.0, row_divider);
        }
        push_clipped_hit(hits, r, HitBtn::SelectMonitor(i), vp.top, vp.bottom);
        cy += row_m;
    }

    let target_title = if let Some(idx) = sel_mon {
        monitors
            .get(idx)
            .map(|m| format!("Dock Configuration: {}", m.id))
            .unwrap_or_else(|| "Dock Configuration".into())
    } else {
        "Dock Configuration: All Monitors".into()
    };
    cy += 14.0;
    draw_section_label(ctx, dwrite, &target_title, cx, cy, cw, sec);
    cy += 22.0;

    let (dock_on, pos_opt, vis_opt, show_on_desktop, adaptive_compact, enable_lbl) = if let Some(idx) = sel_mon {
        if let Some(m) = monitors.get(idx) {
            let mc = cfg.dock.config_for_monitor(&m.id);
            (
                mc.enabled,
                Some(mc.position),
                Some(mc.visibility),
                mc.auto_hide_show_on_desktop,
                mc.adaptive_compact_bar,
                format!("Dock Enabled on {}", m.id),
            )
        } else {
            (
                cfg.dock.default_monitor.enabled,
                Some(cfg.dock.default_monitor.position),
                Some(cfg.dock.default_monitor.visibility),
                cfg.dock.default_monitor.auto_hide_show_on_desktop,
                cfg.dock.default_monitor.adaptive_compact_bar,
                "Dock Enabled".into(),
            )
        }
    } else {
        let all_on = if monitors.is_empty() {
            cfg.dock.default_monitor.enabled
        } else {
            monitors
                .iter()
                .all(|m| cfg.dock.config_for_monitor(&m.id).enabled)
        };
        let all_desktop_on = if monitors.is_empty() {
            cfg.dock.default_monitor.auto_hide_show_on_desktop
        } else {
            monitors
                .iter()
                .all(|m| cfg.dock.config_for_monitor(&m.id).auto_hide_show_on_desktop)
        };
        let all_compact_on = if monitors.is_empty() {
            cfg.dock.default_monitor.adaptive_compact_bar
        } else {
            monitors
                .iter()
                .all(|m| cfg.dock.config_for_monitor(&m.id).adaptive_compact_bar)
        };
        (
            all_on,
            consensus_position(cfg, monitors),
            consensus_visibility(cfg, monitors),
            all_desktop_on,
            all_compact_on,
            "Dock Enabled (All Monitors)".into(),
        )
    };

    let pos_label = match pos_opt {
        Some(DockPosition::Bottom) => tr(lang, "dock.position_bottom"),
        Some(DockPosition::Top) => tr(lang, "dock.position_top"),
        Some(DockPosition::Left) => tr(lang, "dock.position_left"),
        Some(DockPosition::Right) => tr(lang, "dock.position_right"),
        None => "Mixed",
    };
    let vis_label = match vis_opt {
        Some(DockVisibilityMode::ReserveWorkArea) => tr(lang, "dock.visibility_reserve"),
        Some(DockVisibilityMode::AlwaysOnTop) => tr(lang, "dock.visibility_always_on_top"),
        Some(DockVisibilityMode::AutoHide) => tr(lang, "dock.visibility_auto_hide"),
        None => "Mixed",
    };

    let row_h = 40.0;
    let show_autohide_row = matches!(vis_opt, Some(DockVisibilityMode::AutoHide))
        || (vis_opt.is_none()
            && monitors.iter().any(|m| {
                matches!(
                    cfg.dock.config_for_monitor(&m.id).visibility,
                    DockVisibilityMode::AutoHide
                )
            }));
    let show_compact_row = matches!(vis_opt, Some(DockVisibilityMode::ReserveWorkArea))
        || (vis_opt.is_none()
            && monitors.iter().any(|m| {
                matches!(
                    cfg.dock.config_for_monitor(&m.id).visibility,
                    DockVisibilityMode::ReserveWorkArea
                )
            }));
    let autohide_row_p = step_toggle(
        toggle_anim,
        "dock_vis_row_autohide",
        show_autohide_row,
        dt,
        any_anim,
    );
    let compact_row_p = step_toggle(
        toggle_anim,
        "dock_vis_row_compact",
        show_compact_row,
        dt,
        any_anim,
    );
    let card_h = row_h * (12.0 + autohide_row_p + compact_row_p);
    draw_glass_pill(ctx, [cx, cy, cw, card_h], 14.0, soft_group, card_border, 0.75);

    let r1 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, &enable_lbl, [r1[0] + 16.0, r1[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let mon_prog = step_toggle(toggle_anim, "dock_mon_enabled", dock_on, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 9.0, 42.0, 22.0], mon_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r1, HitBtn::ToggleMonitorDock, vp.top, vp.bottom);
    cy += row_h;

    let r2 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "dock.position"), [r2[0] + 16.0, r2[1] + 11.0, cw * 0.48, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, r2, pos_label, tokens, accent, true);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r2, HitBtn::CycleDockPos, vp.top, vp.bottom);
    cy += row_h;

    let r3 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "dock.visibility"), [r3[0] + 16.0, r3[1] + 11.0, cw * 0.44, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, r3, vis_label, tokens, accent, true);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r3, HitBtn::CycleDockVisibility, vp.top, vp.bottom);
    cy += row_h;

    let conditional_rows = [
        (
            autohide_row_p,
            "Auto-Hide Only on Overlap / Fullscreen",
            "dock_autohide_desktop",
            show_on_desktop,
            HitBtn::ToggleDockAutoHideDesktop,
        ),
        (
            compact_row_p,
            "Adaptive Compact Bar (Reserve Space)",
            "dock_adaptive_compact",
            adaptive_compact,
            HitBtn::ToggleDockAdaptiveCompactBar,
        ),
    ];
    for (p, label, anim_key, is_on, hit_btn) in conditional_rows {
        if p > 0.01 {
            let cur_h = row_h * p;
            let slide_y = cy - (1.0 - p) * (row_h * 0.35);
            let pri_a = [pri[0], pri[1], pri[2], pri[3] * p];
            let acc_a = [accent[0], accent[1], accent[2], accent[3] * p];
            let div_a = [
                row_divider[0],
                row_divider[1],
                row_divider[2],
                row_divider[3] * p,
            ];
            let clip_rect = D2D_RECT_F {
                left: cx,
                top: cy,
                right: cx + cw,
                bottom: cy + cur_h,
            };
            unsafe {
                ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            draw_text(
                ctx,
                dwrite,
                label,
                [cx + 16.0, slide_y + 11.0, cw - 92.0, 20.0],
                13.0,
                500,
                pri_a,
                false,
                false,
            );
            let prog = step_toggle(toggle_anim, anim_key, is_on, dt, any_anim);
            draw_toggle_switch_animated(
                ctx,
                [cx + cw - 58.0, slide_y + 9.0, 42.0, 22.0],
                prog,
                acc_a,
                tokens,
            );
            draw_hairline_h(ctx, cx + 16.0, cy + cur_h, cw - 32.0, div_a);
            unsafe {
                ctx.PopAxisAlignedClip();
            }
            if p > 0.7 {
                push_clipped_hit(hits, [cx, cy, cw, cur_h], hit_btn, vp.top, vp.bottom);
            }
            cy += cur_h;
        }
    }

    let r4 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "dock.clock_24h"), [r4[0] + 16.0, r4[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let clk_prog = step_toggle(toggle_anim, "dock_clock_24h", cfg.dock.clock_24h, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r4[0] + cw - 58.0, r4[1] + 9.0, 42.0, 22.0], clk_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r4, HitBtn::ToggleDockClock24h, vp.top, vp.bottom);
    cy += row_h;

    let r4b = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "dock.clock_seconds"), [r4b[0] + 16.0, r4b[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let sec_prog = step_toggle(toggle_anim, "dock_clock_seconds", cfg.dock.clock_show_seconds, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r4b[0] + cw - 58.0, r4b[1] + 9.0, 42.0, 22.0], sec_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r4b, HitBtn::ToggleDockClockSeconds, vp.top, vp.bottom);
    cy += row_h;

    let r5 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Show Live Lyrics in Dock", [r5[0] + 16.0, r5[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let lyr_prog = step_toggle(toggle_anim, "dock_lyrics", cfg.dock.show_lyrics_in_dock, dt, any_anim);
    draw_toggle_switch_animated(ctx, [r5[0] + cw - 58.0, r5[1] + 9.0, 42.0, 22.0], lyr_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r5, HitBtn::ToggleDockLyrics, vp.top, vp.bottom);
    cy += row_h;

    let r6 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Weather Temperature Unit", [r6[0] + 16.0, r6[1] + 11.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
    let temp_lbl = if cfg.dock.weather_fahrenheit { "Fahrenheit (F)" } else { "Celsius (C)" };
    draw_value_pill(ctx, dwrite, r6, temp_lbl, tokens, accent, true);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, r6, HitBtn::ToggleWeatherFahrenheit, vp.top, vp.bottom);
    cy += row_h;

    let extra_dock_toggles = [
        (
            "dock_window_previews",
            tr(lang, "dock.window_previews"),
            cfg.dock.show_window_previews,
            HitBtn::ToggleDockWindowPreviews,
        ),
        (
            "dock_drag_drop",
            tr(lang, "dock.drag_drop"),
            cfg.dock.enable_drag_drop,
            HitBtn::ToggleDockDragDrop,
        ),
        (
            "dock_attention_badges",
            tr(lang, "dock.attention_badges"),
            cfg.dock.show_attention_badges,
            HitBtn::ToggleDockAttentionBadges,
        ),
        (
            "dock_progress_indicators",
            tr(lang, "dock.progress_indicators"),
            cfg.dock.show_progress_indicators,
            HitBtn::ToggleDockProgressIndicators,
        ),
    ];
    for (tkey, lbl, on, act) in extra_dock_toggles {
        let r = [cx, cy, cw, row_h];
        draw_text(ctx, dwrite, lbl, [r[0] + 16.0, r[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
        let prog = step_toggle(toggle_anim, tkey, on, dt, any_anim);
        draw_toggle_switch_animated(ctx, [r[0] + cw - 58.0, r[1] + 9.0, 42.0, 22.0], prog, accent, tokens);
        draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
        push_clipped_hit(hits, r, act, vp.top, vp.bottom);
        cy += row_h;
    }

    let r7 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Windows Taskbar Apps", [r7[0] + 16.0, r7[1] + 11.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, r7, "Import Pinned", tokens, accent, true);
    push_clipped_hit(hits, r7, HitBtn::ImportPinnedApps, vp.top, vp.bottom);
    cy += row_h + 16.0;

    // HaloBar Dock Widgets section
    draw_section_label(ctx, dwrite, tr(lang, "dock.modules"), cx, cy, cw * 0.6, sec);
    let add_btn_r = [cx + cw - 178.0, cy - 4.0, 178.0, 24.0];
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        add_btn_r,
        "+ Add Custom Shortcut",
        HitBtn::AddCustomDockButton,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 24.0;

    let active_mcfg = active_dock_monitor_cfg(cfg, monitors, sel_mon);
    let mut dock_widgets: Vec<DockWidgetConfig> = active_mcfg
        .effective_widgets(&cfg.dock.custom_buttons)
        .into_iter()
        .filter(|w| !matches!(w.kind, DockWidgetKind::Launcher | DockWidgetKind::AppsStrip))
        .collect();
    for opt_kind in [
        DockWidgetKind::Notifications,
        DockWidgetKind::FolderStack,
        DockWidgetKind::VirtualDesktops,
        DockWidgetKind::FocusMode,
    ] {
        if !dock_widgets.iter().any(|w| w.kind == opt_kind) {
            let insert_idx = dock_widgets
                .iter()
                .position(|w| w.kind == DockWidgetKind::TrayOverflow)
                .unwrap_or(dock_widgets.len());
            dock_widgets.insert(
                insert_idx,
                DockWidgetConfig {
                    id: opt_kind.default_id().into(),
                    kind: opt_kind,
                    zone: opt_kind.default_zone(),
                    visible: false,
                    label: String::new(),
                    command: String::new(),
                    args: String::new(),
                    icon_path: String::new(),
                },
            );
        }
    }
    let w_row_h = 38.0;
    if !dock_widgets.is_empty() {
        draw_glass_pill(
            ctx,
            [cx, cy, cw, dock_widgets.len() as f32 * w_row_h],
            14.0,
            soft_group,
            card_border,
            0.75,
        );
        for (wi, dw) in dock_widgets.iter().enumerate() {
            let wr = [cx, cy, cw, w_row_h];
            let is_hl = view.highlighted_dock_widget_id == Some(dw.id.as_str());
            if is_hl {
                draw_glass_pill(
                    ctx,
                    [wr[0] + 4.0, wr[1] + 3.0, wr[2] - 8.0, wr[3] - 6.0],
                    9.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                    [accent[0], accent[1], accent[2], 0.30],
                    0.75,
                );
            }
            let title = if dw.kind == DockWidgetKind::CustomButton && !dw.label.is_empty() {
                format!("{} ({})", dw.label, dw.command)
            } else {
                match dw.kind {
                    DockWidgetKind::Notifications => tr(lang, "notifications.title").to_string(),
                    DockWidgetKind::FolderStack => tr(lang, "stacks.title").to_string(),
                    DockWidgetKind::VirtualDesktops => {
                        tr(lang, "virtual_desktops.title").to_string()
                    }
                    DockWidgetKind::FocusMode => tr(lang, "focus.title").to_string(),
                    other => other.display_name().to_string(),
                }
            };
            draw_text(
                ctx,
                dwrite,
                &title,
                [wr[0] + 16.0, wr[1] + 10.0, cw - 230.0, 18.0],
                12.4,
                if dw.visible { 600 } else { 400 },
                if dw.visible { pri } else { sec },
                false,
                false,
            );

            let zone_lbl = match dw.zone {
                DockZone::Left => tr(lang, "dock.position_left"),
                DockZone::Center => tr(lang, "dock.zone_center"),
                DockZone::Right => tr(lang, "dock.position_right"),
            };
            let mut bx = wr[0] + cw - 208.0;
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [bx, wr[1] + 7.0, 52.0, 24.0],
                zone_lbl,
                HitBtn::CycleDockWidgetZone {
                    widget_id: dw.id.clone(),
                },
                tokens,
                accent,
                false,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            bx += 56.0;
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [bx, wr[1] + 7.0, 28.0, 24.0],
                "<",
                HitBtn::MoveDockWidget {
                    widget_id: dw.id.clone(),
                    delta: -1,
                },
                tokens,
                accent,
                false,
                !dw.visible,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            bx += 32.0;
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [bx, wr[1] + 7.0, 28.0, 24.0],
                ">",
                HitBtn::MoveDockWidget {
                    widget_id: dw.id.clone(),
                    delta: 1,
                },
                tokens,
                accent,
                false,
                !dw.visible,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            bx += 34.0;
            if dw.kind == DockWidgetKind::CustomButton {
                draw_compact_btn(
                    ctx,
                    dwrite,
                    hits,
                    [bx, wr[1] + 7.0, 24.0, 24.0],
                    "x",
                    HitBtn::RemoveCustomDockButton { id: dw.id.clone() },
                    tokens,
                    accent,
                    false,
                    false,
                    cursor_dip,
                    vp.top,
                    vp.bottom,
                );
            }
            let vis_btn = [wr[0] + cw - 52.0, wr[1] + 7.0, 38.0, 24.0];
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                vis_btn,
                if dw.visible {
                    tr(lang, "common.on")
                } else {
                    tr(lang, "common.off")
                },
                HitBtn::ToggleDockWidget {
                    widget_id: dw.id.clone(),
                    kind: dw.kind,
                },
                tokens,
                accent,
                dw.visible,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if wi + 1 < dock_widgets.len() {
                draw_hairline_h(ctx, cx + 16.0, cy + w_row_h, cw - 32.0, row_divider);
            }
            cy += w_row_h;
        }
    }
    cy += 16.0;

    // Pinned Apps list with Move Up/Left, Move Down/Right, Remove
    draw_section_label(
        ctx,
        dwrite,
        &format!("{} ({})", tr(lang, "dock.pinned_apps"), cfg.dock.pinned_apps.len()),
        cx,
        cy,
        cw,
        sec,
    );
    cy += 22.0;
    let p_row_h = 38.0;
    if cfg.dock.pinned_apps.is_empty() {
        let empty_r = [cx, cy, cw, 40.0];
        draw_glass_pill(ctx, empty_r, 12.0, soft_group, card_border, 0.75);
        draw_text(
            ctx,
            dwrite,
            "No pinned apps. Right-click any running app on the Dock to pin it.",
            [empty_r[0] + 16.0, empty_r[1] + 11.0, cw - 32.0, 18.0],
            12.0,
            400,
            sec,
            false,
            false,
        );
        cy += 50.0;
    } else {
        draw_glass_pill(
            ctx,
            [cx, cy, cw, cfg.dock.pinned_apps.len() as f32 * p_row_h],
            14.0,
            soft_group,
            card_border,
            0.75,
        );
        let total_pinned = cfg.dock.pinned_apps.len();
        for (pi, app) in cfg.dock.pinned_apps.iter().enumerate() {
            let pr = [cx, cy, cw, p_row_h];
            if view.highlighted_pinned_idx == Some(pi) {
                draw_glass_pill(
                    ctx,
                    [pr[0] + 4.0, pr[1] + 3.0, pr[2] - 8.0, pr[3] - 6.0],
                    9.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                    [accent[0], accent[1], accent[2], 0.30],
                    0.75,
                );
            }
            let label = format!("{}. {}  ({})", pi + 1, app.name, app.exec_path);
            draw_text(
                ctx,
                dwrite,
                &label,
                [pr[0] + 16.0, pr[1] + 10.0, cw - 178.0, 18.0],
                12.3,
                500,
                pri,
                false,
                false,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [pr[0] + cw - 156.0, pr[1] + 7.0, 34.0, 24.0],
                "Up",
                HitBtn::MovePinnedApp { index: pi, delta: -1 },
                tokens,
                accent,
                false,
                pi == 0,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [pr[0] + cw - 118.0, pr[1] + 7.0, 44.0, 24.0],
                "Down",
                HitBtn::MovePinnedApp { index: pi, delta: 1 },
                tokens,
                accent,
                false,
                pi + 1 >= total_pinned,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [pr[0] + cw - 68.0, pr[1] + 7.0, 56.0, 24.0],
                "Remove",
                HitBtn::RemovePinnedApp { index: pi },
                tokens,
                accent,
                false,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if pi + 1 < total_pinned {
                draw_hairline_h(ctx, cx + 16.0, cy + p_row_h, cw - 32.0, row_divider);
            }
            cy += p_row_h;
        }
        cy += 12.0;
    }

    // Folder Stacks section
    cy += 8.0;
    draw_section_label(
        ctx,
        dwrite,
        &format!("{} ({})", tr(lang, "stacks.title"), cfg.dock.stacks.len()),
        cx,
        cy,
        cw * 0.6,
        sec,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 134.0, cy - 4.0, 134.0, 24.0],
        &format!("+ {}", tr(lang, "stacks.add")),
        HitBtn::AddDockStack,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 24.0;

    if cfg.dock.stacks.is_empty() {
        let empty_s = [cx, cy, cw, 40.0];
        draw_glass_pill(ctx, empty_s, 12.0, soft_group, card_border, 0.75);
        draw_text(
            ctx,
            dwrite,
            tr(lang, "stacks.empty_config"),
            [empty_s[0] + 16.0, empty_s[1] + 11.0, cw - 32.0, 18.0],
            11.8,
            400,
            sec,
            false,
            true,
        );
        cy += 50.0;
    } else {
        let s_row_h = 40.0;
        let total_s = cfg.dock.stacks.len();
        draw_glass_pill(
            ctx,
            [cx, cy, cw, total_s as f32 * s_row_h],
            14.0,
            soft_group,
            card_border,
            0.75,
        );
        for (si, st) in cfg.dock.stacks.iter().enumerate() {
            let sr = [cx, cy, cw, s_row_h];
            let path_disp = if st.folder_path.is_empty() {
                tr(lang, "stacks.downloads_default").to_string()
            } else {
                st.folder_path.clone()
            };
            let title = format!("{} - {}", st.name, path_disp);
            draw_text(
                ctx,
                dwrite,
                &title,
                [sr[0] + 16.0, sr[1] + 11.0, cw - 160.0, 18.0],
                12.2,
                500,
                pri,
                false,
                true,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [sr[0] + cw - 134.0, sr[1] + 8.0, 62.0, 24.0],
                tr(lang, "common.browse"),
                HitBtn::PickDockStackFolder(si),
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
                [sr[0] + cw - 66.0, sr[1] + 8.0, 54.0, 24.0],
                tr(lang, "common.delete"),
                HitBtn::RemoveDockStack(si),
                tokens,
                accent,
                false,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if si + 1 < total_s {
                draw_hairline_h(ctx, cx + 16.0, cy + s_row_h, cw - 32.0, row_divider);
            }
            cy += s_row_h;
        }
        cy += 12.0;
    }

    c.cy = cy;
}
