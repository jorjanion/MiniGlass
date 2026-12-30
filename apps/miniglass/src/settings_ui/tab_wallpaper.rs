use miniglass_core::config::{LiveShaderKind, ScreensaverStyle, WallpaperPackMode};
use miniglass_core::i18n::tr;
use miniglass_core::{ThemeId, WallpaperTransition};
use miniglass_render::{draw_glass_pill, draw_hairline_h, draw_text, draw_toggle_switch_animated};
use super::state::{format_wallpaper_label, step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_compact_btn, draw_section_label, draw_value_pill, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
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

    draw_section_label(ctx, dwrite, tr(lang, "wallpaper.title"), cx, cy, cw, sec);
    cy += 22.0;

    let pack_modes = [
        ("Auto-Match Theme", WallpaperPackMode::AutoMatchTheme, matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::AutoMatchTheme)),
        ("Theme Pack", WallpaperPackMode::ThemePack(cfg.theme), matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::ThemePack(_))),
        ("Custom Folder", WallpaperPackMode::CustomFolder, matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::CustomFolder)),
    ];
    let seg_w = (cw - 16.0) / 3.0;
    for (i, (lbl, mode, active)) in pack_modes.into_iter().enumerate() {
        let r = [cx + i as f32 * (seg_w + 8.0), cy, seg_w, 34.0];
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            r,
            lbl,
            HitBtn::SetWallpaperPackMode(mode),
            tokens,
            accent,
            active,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 42.0;

    if let WallpaperPackMode::ThemePack(selected_theme) = cfg.wallpaper.pack_mode {
        let themes = ThemeId::all();
        let tw = (cw - 24.0) / 4.0;
        for (i, tid) in themes.into_iter().enumerate() {
            let r = [cx + i as f32 * (tw + 8.0), cy, tw, 28.0];
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                r,
                tid.display_name(),
                HitBtn::SetWallpaperPackMode(WallpaperPackMode::ThemePack(tid)),
                tokens,
                accent,
                tid == selected_theme,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
        }
        cy += 36.0;
    }

    let row_h = 42.0;
    let show_folder_row = matches!(cfg.wallpaper.pack_mode, WallpaperPackMode::CustomFolder);
    let card_rows = if show_folder_row { 5.0 } else { 4.0 };
    draw_glass_pill(ctx, [cx, cy, cw, row_h * card_rows], 14.0, soft_group, card_border, 0.75);

    if show_folder_row {
        let folder_lbl = if cfg.wallpaper.folder_path.is_empty() {
            "Choose Folder...".to_string()
        } else {
            cfg.wallpaper.folder_path.clone()
        };
        let wf = [cx, cy, cw, row_h];
        draw_text(ctx, dwrite, "Custom Wallpaper Folder", [wf[0] + 16.0, wf[1] + 12.0, cw * 0.44, 20.0], 13.0, 500, pri, false, false);
        draw_value_pill(ctx, dwrite, wf, &folder_lbl, tokens, accent, cfg.wallpaper.folder_path.is_empty());
        draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
        push_clipped_hit(hits, wf, HitBtn::PickWallpaperFolder, vp.top, vp.bottom);
        cy += row_h;
    }

    let w_nav = [cx, cy, cw, row_h];
    let cur_wp_lbl = view
        .current_wallpaper_path
        .map(format_wallpaper_label)
        .unwrap_or_else(|| "Browse Active Pack".to_string());
    draw_text(
        ctx,
        dwrite,
        &format!("Active: {cur_wp_lbl}"),
        [w_nav[0] + 16.0, w_nav[1] + 12.0, cw - 300.0, 20.0],
        13.0,
        500,
        pri,
        false,
        true,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [w_nav[0] + cw - 278.0, w_nav[1] + 8.0, 74.0, 26.0],
        tr(lang, "common.back"),
        HitBtn::PrevWallpaper,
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
        [w_nav[0] + cw - 198.0, w_nav[1] + 8.0, 66.0, 26.0],
        tr(lang, "wallpaper.next"),
        HitBtn::NextWallpaper,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    if let Some(cur_path) = view.current_wallpaper_path {
        let is_vetoed = cfg.wallpaper.is_wallpaper_excluded(cur_path);
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            [w_nav[0] + cw - 126.0, w_nav[1] + 8.0, 112.0, 26.0],
            if is_vetoed { "Unveto Current" } else { "Veto Current" },
            HitBtn::ToggleWallpaperVeto(cur_path.to_path_buf()),
            tokens,
            accent,
            is_vetoed,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    cy += row_h;

    let w_pause_tog = [cx, cy, cw, row_h];
    draw_text(
        ctx,
        dwrite,
        tr(lang, "wallpaper.pause_rotation"),
        [w_pause_tog[0] + 16.0, w_pause_tog[1] + 12.0, cw - 92.0, 20.0],
        13.0,
        500,
        pri,
        false,
        false,
    );
    let pause_prog = step_toggle(
        toggle_anim,
        "wp_rot_paused",
        cfg.wallpaper.rotation_paused,
        dt,
        any_anim,
    );
    draw_toggle_switch_animated(
        ctx,
        [w_pause_tog[0] + cw - 58.0, w_pause_tog[1] + 10.0, 42.0, 22.0],
        pause_prog,
        accent,
        tokens,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(
        hits,
        w_pause_tog,
        HitBtn::ToggleWallpaperRotationPaused,
        vp.top,
        vp.bottom,
    );
    cy += row_h;

    let w_sync_tog = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Auto-Sync Online Curated Theme Packs", [w_sync_tog[0] + 16.0, w_sync_tog[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let sync_prog = step_toggle(toggle_anim, "wp_online_sync", cfg.wallpaper.online_sync_enabled, dt, any_anim);
    draw_toggle_switch_animated(ctx, [w_sync_tog[0] + cw - 58.0, w_sync_tog[1] + 10.0, 42.0, 22.0], sync_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, w_sync_tog, HitBtn::ToggleWallpaperOnlineSync, vp.top, vp.bottom);
    cy += row_h;

    let w_sync_btn = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Download Curated Wallpapers Now", [w_sync_btn[0] + 16.0, w_sync_btn[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, w_sync_btn, "Sync Online Pack", tokens, accent, true);
    push_clipped_hit(hits, w_sync_btn, HitBtn::SyncOnlineWallpaperPack, vp.top, vp.bottom);
    cy += row_h + 16.0;

    if !view.wallpaper_paths.is_empty() {
        let total_wp = view.wallpaper_paths.len();
        let in_rot = view
            .wallpaper_paths
            .iter()
            .filter(|p| !cfg.wallpaper.is_wallpaper_excluded(p))
            .count();
        draw_section_label(
            ctx,
            dwrite,
            &format!("Pack Wallpapers & Rotation Filter ({in_rot}/{total_wp} in rotation)"),
            cx,
            cy,
            cw,
            sec,
        );
        cy += 22.0;

        let wp_row_h = 36.0;
        draw_glass_pill(
            ctx,
            [cx, cy, cw, total_wp as f32 * wp_row_h],
            14.0,
            soft_group,
            card_border,
            0.75,
        );
        for (wi, wp_path) in view.wallpaper_paths.iter().enumerate() {
            let wr = [cx, cy, cw, wp_row_h];
            let is_active = view.current_wallpaper_path == Some(wp_path.as_path());
            let is_vetoed = cfg.wallpaper.is_wallpaper_excluded(wp_path);
            if is_active {
                draw_glass_pill(
                    ctx,
                    [wr[0] + 4.0, wr[1] + 3.0, wr[2] - 8.0, wr[3] - 6.0],
                    9.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
            }
            let label = format_wallpaper_label(wp_path);
            let mut lbl_col = if is_vetoed { sec } else { pri };
            if is_vetoed {
                lbl_col[3] *= 0.65;
            }
            draw_text(
                ctx,
                dwrite,
                &label,
                [wr[0] + 16.0, wr[1] + 9.0, cw - 180.0, 18.0],
                12.2,
                if is_active { 600 } else { 500 },
                lbl_col,
                false,
                true,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [wr[0] + cw - 154.0, wr[1] + 6.0, 54.0, 24.0],
                if is_active { "Active" } else { "Use" },
                HitBtn::SelectWallpaper(wi),
                tokens,
                accent,
                is_active,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            draw_compact_btn(
                ctx,
                dwrite,
                hits,
                [wr[0] + cw - 94.0, wr[1] + 6.0, 82.0, 24.0],
                if is_vetoed { "Vetoed" } else { "In Rotation" },
                HitBtn::ToggleWallpaperVeto(wp_path.clone()),
                tokens,
                accent,
                !is_vetoed,
                false,
                cursor_dip,
                vp.top,
                vp.bottom,
            );
            if wi + 1 < total_wp {
                draw_hairline_h(ctx, cx + 16.0, cy + wp_row_h, cw - 32.0, row_divider);
            }
            cy += wp_row_h;
        }
        cy += 16.0;
    }

    draw_section_label(ctx, dwrite, tr(lang, "wallpaper.transition"), cx, cy, cw, sec);
    cy += 22.0;
    let all_trans = WallpaperTransition::all();
    let tw = (cw - 16.0) / 3.0;
    for (i, tr) in all_trans.into_iter().enumerate() {
        let col = i % 3;
        let row = i / 3;
        let r = [cx + col as f32 * (tw + 8.0), cy + row as f32 * 34.0, tw, 28.0];
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            r,
            tr.display_name(),
            HitBtn::SetWallpaperTransition(tr),
            tokens,
            accent,
            cfg.wallpaper.transition == tr,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 76.0;

    draw_section_label(ctx, dwrite, tr(lang, "wallpaper.interval"), cx, cy, cw, sec);
    cy += 22.0;
    let cur_secs = cfg.wallpaper.effective_rotate_interval_seconds();
    let intervals = [(30u32, "30s"), (60, "1m"), (300, "5m"), (900, "15m"), (1800, "30m"), (3600, "1h")];
    let iw = (cw - 40.0) / 6.0;
    for (i, (secs, lbl)) in intervals.into_iter().enumerate() {
        let r = [cx + i as f32 * (iw + 8.0), cy, iw, 28.0];
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            r,
            lbl,
            HitBtn::SetWallpaperInterval(secs),
            tokens,
            accent,
            cur_secs == secs,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 38.0;

    draw_section_label(ctx, dwrite, "Transition Duration", cx, cy, cw, sec);
    cy += 22.0;
    let durations = [(450u32, "450ms"), (700, "700ms"), (950, "950ms"), (1400, "1400ms")];
    let dw = (cw - 24.0) / 4.0;
    for (i, (ms, lbl)) in durations.into_iter().enumerate() {
        let r = [cx + i as f32 * (dw + 8.0), cy, dw, 28.0];
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            r,
            lbl,
            HitBtn::SetWallpaperTransitionDuration(ms),
            tokens,
            accent,
            cfg.wallpaper.transition_duration_ms == ms,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 42.0;

    // Live HLSL Shaders & Video Wallpaper section
    draw_section_label(ctx, dwrite, tr(lang, "wallpaper.live_shader"), cx, cy, cw, sec);
    cy += 22.0;
    let shaders = LiveShaderKind::all();
    let sh_w = (cw - 24.0) / 4.0;
    for (i, kind) in shaders.into_iter().enumerate() {
        let sr = [cx + i as f32 * (sh_w + 8.0), cy, sh_w, 30.0];
        let lbl = match kind {
            LiveShaderKind::None => tr(lang, "wallpaper.live_shader_none"),
            LiveShaderKind::LiquidCaustics => tr(lang, "wallpaper.live_shader_caustics"),
            LiveShaderKind::AuroraDrift => tr(lang, "wallpaper.live_shader_aurora"),
            LiveShaderKind::WeatherSky => tr(lang, "wallpaper.live_shader_weather"),
        };
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            sr,
            lbl,
            HitBtn::SetWallpaperLiveShader(kind),
            tokens,
            accent,
            cfg.wallpaper.live_shader == kind,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 40.0;

    draw_section_label(ctx, dwrite, tr(lang, "wallpaper.video"), cx, cy, cw, sec);
    cy += 22.0;
    let vid_card = [cx, cy, cw, 62.0];
    draw_glass_pill(ctx, vid_card, 14.0, soft_group, card_border, 0.75);
    let vid_label = cfg
        .wallpaper
        .video_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| std::path::Path::new(s).file_name().and_then(|n| n.to_str()))
        .unwrap_or_else(|| tr(lang, "wallpaper.video_path"));
    draw_text(
        ctx,
        dwrite,
        vid_label,
        [vid_card[0] + 16.0, vid_card[1] + 10.0, cw - 190.0, 18.0],
        12.8,
        600,
        pri,
        false,
        true,
    );
    draw_text(
        ctx,
        dwrite,
        tr(lang, "wallpaper.video_hint"),
        [vid_card[0] + 16.0, vid_card[1] + 32.0, cw - 190.0, 16.0],
        10.6,
        400,
        sec,
        false,
        true,
    );
    let has_vid = cfg
        .wallpaper
        .video_path
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [vid_card[0] + cw - 166.0, vid_card[1] + 17.0, 82.0, 28.0],
        tr(lang, "common.browse"),
        HitBtn::PickWallpaperVideo,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [vid_card[0] + cw - 78.0, vid_card[1] + 17.0, 64.0, 28.0],
        tr(lang, "common.reset"),
        HitBtn::ClearWallpaperVideo,
        tokens,
        accent,
        false,
        !has_vid,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 78.0;

    draw_section_label(ctx, dwrite, tr(lang, "screensaver.title"), cx, cy, cw, sec);
    cy += 22.0;
    let styles = ScreensaverStyle::all();
    let sw_btn = (cw - 16.0) / 3.0;
    for (i, st) in styles.into_iter().enumerate() {
        let r = [cx + i as f32 * (sw_btn + 8.0), cy, sw_btn, 32.0];
        draw_compact_btn(
            ctx,
            dwrite,
            hits,
            r,
            st.display_name(),
            HitBtn::SetScreensaverStyle(st),
            tokens,
            accent,
            cfg.screensaver.style == st,
            false,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
    }
    cy += 40.0;

    draw_glass_pill(ctx, [cx, cy, cw, row_h * 6.0], 14.0, soft_group, card_border, 0.75);

    let sd = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Show Date Below Clock", [sd[0] + 16.0, sd[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let sd_prog = step_toggle(toggle_anim, "ss_show_date", cfg.screensaver.show_date, dt, any_anim);
    draw_toggle_switch_animated(ctx, [sd[0] + cw - 58.0, sd[1] + 10.0, 42.0, 22.0], sd_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, sd, HitBtn::ToggleScreensaverShowDate, vp.top, vp.bottom);
    cy += row_h;

    let sa = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Show Animated Seconds Arc", [sa[0] + 16.0, sa[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let sa_prog = step_toggle(toggle_anim, "ss_seconds_arc", cfg.screensaver.show_seconds_arc, dt, any_anim);
    draw_toggle_switch_animated(ctx, [sa[0] + cw - 58.0, sa[1] + 10.0, 42.0, 22.0], sa_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, sa, HitBtn::ToggleScreensaverSecondsArc, vp.top, vp.bottom);
    cy += row_h;

    let s1 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "screensaver.oled_shift"), [s1[0] + 16.0, s1[1] + 12.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
    let ss_prog = step_toggle(toggle_anim, "ss_pixel_shift", cfg.screensaver.oled_pixel_shift, dt, any_anim);
    draw_toggle_switch_animated(ctx, [s1[0] + cw - 58.0, s1[1] + 10.0, 42.0, 22.0], ss_prog, accent, tokens);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, s1, HitBtn::TogglePixelShift, vp.top, vp.bottom);
    cy += row_h;

    let timeout_min = cfg.screensaver.idle_timeout_seconds / 60;
    let timeout_lbl = if timeout_min >= 1 {
        format!("{timeout_min} min")
    } else {
        format!("{} sec", cfg.screensaver.idle_timeout_seconds)
    };
    let s2 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "screensaver.idle_timeout"), [s2[0] + 16.0, s2[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, s2, &timeout_lbl, tokens, accent, false);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, s2, HitBtn::CycleSaverTimeout, vp.top, vp.bottom);
    cy += row_h;

    let s3 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Peak OLED Luminance", [s3[0] + 16.0, s3[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(
        ctx,
        dwrite,
        s3,
        &format!("{:.0}%", cfg.screensaver.max_brightness * 100.0),
        tokens,
        accent,
        false,
    );
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, s3, HitBtn::CycleSaverBrightness, vp.top, vp.bottom);
    cy += row_h;

    let s4 = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "screensaver.title"), [s4[0] + 16.0, s4[1] + 12.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, s4, tr(lang, "screensaver.preview"), tokens, accent, true);
    push_clipped_hit(hits, s4, HitBtn::PreviewScreensaver, vp.top, vp.bottom);
    cy += row_h + 12.0;

    c.cy = cy;
}
