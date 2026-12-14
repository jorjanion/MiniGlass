use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{tr, truncate_chars, Language};
use miniglass_core::ThemeTokens;
use miniglass_render::{
    draw_app_icon_fallback, draw_brand_mark, draw_close_icon, draw_external_icon, draw_folder_icon,
    draw_gear_icon, draw_glass_pill, draw_search_icon, draw_terminal_vector_icon, draw_text,
    draw_text_centered, hairline_color, surface_fill,
};

use crate::apps_index::AppIconCache;
use crate::helpers::{
    draw_text_left_vcentered, draw_text_right_vcentered, inset_rect, measure_text_width,
    point_in_rect,
};
use crate::quick_actions::QuickCommand;
use crate::render_launchpad::{draw_cached_bitmap_icon, tile_squircle_colors};
use crate::search::{SearchResult, SearchResultKind};
use crate::{ClickTarget, HitRect, LauncherLayout};

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_spotlight_search_bar(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    query: &str,
    search_focused: bool,
    caret_on: bool,
    result_count: usize,
    lang: Language,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let [bar_x, bar_y, bar_w, bar_h] = rect;
    let pill_r = bar_h * 0.5;
    let active = !query.is_empty();

    // Crisp focus ring immediately on open + stronger glow when typing
    if search_focused || active {
        let glow_alpha = if active {
            if tokens.oled_pure { 0.12 } else { 0.16 }
        } else if tokens.oled_pure {
            0.06
        } else {
            0.09
        };
        let rim_alpha = if active { 0.56 } else { 0.36 };
        draw_glass_pill(
            ctx,
            [bar_x - 1.0, bar_y - 1.0, bar_w + 2.0, bar_h + 2.0],
            pill_r + 1.0,
            [0.0; 4],
            [accent[0], accent[1], accent[2], glow_alpha],
            4.0,
        );
        draw_glass_pill(
            ctx,
            [bar_x + 0.5, bar_y + 0.5, bar_w - 1.0, bar_h - 1.0],
            pill_r - 0.5,
            [0.0; 4],
            [accent[0], accent[1], accent[2], rim_alpha],
            1.1,
        );
    } else {
        draw_glass_pill(
            ctx,
            [bar_x + 0.5, bar_y + 0.5, bar_w - 1.0, bar_h - 1.0],
            pill_r - 0.5,
            [0.0; 4],
            hairline_color(tokens, 0.18),
            0.9,
        );
    }

    let icon_sz = 22.0;
    let icon_col = if active || search_focused {
        accent
    } else {
        [accent[0], accent[1], accent[2], 0.90]
    };
    draw_search_icon(
        ctx,
        d2d_factory,
        [bar_x + 20.0, bar_y + (bar_h - icon_sz) * 0.5, icon_sz, icon_sz],
        icon_col,
    );

    let text_x = bar_x + 52.0;
    let right_reserve = if active { 132.0 } else { 150.0 };
    let text_w = (bar_w - 52.0 - right_reserve).max(120.0);
    let caret_h = 22.0;

    if query.is_empty() {
        if caret_on {
            draw_glass_pill(
                ctx,
                [text_x, bar_y + (bar_h - caret_h) * 0.5, 2.0, caret_h],
                1.0,
                accent,
                [0.0; 4],
                0.0,
            );
        }
        draw_text_left_vcentered(
            ctx,
            dwrite,
            tr(lang, "launcher.search_placeholder"),
            [text_x + 5.0, bar_y, (text_w - 5.0).max(80.0), bar_h],
            16.0,
            400,
            tokens.text_secondary,
        );

        // Sleek right-side quick mode hint pills
        let pill_fill = surface_fill(tokens, 0.08);
        let pill_border = hairline_color(tokens, 0.14);
        let web_pill = [bar_x + bar_w - 68.0, bar_y + (bar_h - 24.0) * 0.5, 52.0, 24.0];
        let math_pill = [web_pill[0] - 64.0, web_pill[1], 56.0, 24.0];
        draw_glass_pill(ctx, math_pill, 12.0, pill_fill, pill_border, 0.7);
        draw_text_centered(
            ctx,
            dwrite,
            "= Math",
            math_pill,
            10.5,
            500,
            tokens.text_secondary,
        );
        draw_glass_pill(ctx, web_pill, 12.0, pill_fill, pill_border, 0.7);
        draw_text_centered(
            ctx,
            dwrite,
            "? Web",
            web_pill,
            10.5,
            500,
            tokens.text_secondary,
        );
    } else {
        draw_text_left_vcentered(
            ctx,
            dwrite,
            query,
            [text_x, bar_y, text_w, bar_h],
            16.5,
            500,
            tokens.text_primary,
        );

        if caret_on {
            let caret_x =
                text_x + measure_text_width(dwrite, query, 16.5, 500, text_w).min(text_w - 4.0) + 2.5;
            draw_glass_pill(
                ctx,
                [caret_x, bar_y + (bar_h - caret_h) * 0.5, 2.0, caret_h],
                1.0,
                accent,
                [0.0; 4],
                0.0,
            );
        }

        let clear_sz = 26.0;
        let clear_r = [
            bar_x + bar_w - clear_sz - 16.0,
            bar_y + (bar_h - clear_sz) * 0.5,
            clear_sz,
            clear_sz,
        ];
        let clear_hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, clear_r));
        draw_glass_pill(
            ctx,
            clear_r,
            clear_sz * 0.5,
            surface_fill(tokens, if clear_hovered { 0.18 } else { 0.09 }),
            hairline_color(tokens, if clear_hovered { 0.24 } else { 0.12 }),
            0.75,
        );
        draw_close_icon(
            ctx,
            d2d_factory,
            inset_rect(clear_r, 4.0),
            tokens.text_secondary,
        );
        hits.push(HitRect {
            rect: clear_r,
            action: ClickTarget::ClearQuery,
        });

        let count_label = if result_count == 1 {
            tr(lang, "launcher.match_singular").to_string()
        } else {
            format!("{result_count} {}", tr(lang, "launcher.match_plural"))
        };
        draw_text_right_vcentered(
            ctx,
            dwrite,
            &count_label,
            [clear_r[0] - 88.0, bar_y, 78.0, bar_h],
            11.0,
            500,
            tokens.text_secondary,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_spotlight_results(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    layout: &LauncherLayout,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    results: &[SearchResult],
    selected_idx: usize,
    lang: Language,
    hover_dip: Option<[f32; 2]>,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) {
    let [drop_x, drop_y, drop_w, drop_h] = layout.drop_rect;
    draw_glass_pill(
        ctx,
        [drop_x + 0.5, drop_y + 0.5, drop_w - 1.0, drop_h - 1.0],
        21.5,
        [0.0; 4],
        hairline_color(tokens, 0.14),
        0.8,
    );

    let pad = 10.0;
    let row_h = 54.0;
    let row_gap = 4.0;

    for (i, res) in results.iter().take(layout.visible_results).enumerate() {
        let ry = drop_y + pad + i as f32 * (row_h + row_gap);
        let row_r = [drop_x + pad, ry, drop_w - pad * 2.0, row_h];
        let selected = i == selected_idx;
        let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, row_r));

        if selected {
            let sel_alpha = if tokens.oled_pure {
                0.18
            } else if tokens.dark {
                0.22
            } else {
                0.16
            };
            draw_glass_pill(
                ctx,
                row_r,
                13.0,
                [accent[0], accent[1], accent[2], sel_alpha],
                [accent[0], accent[1], accent[2], 0.42],
                1.0,
            );
            draw_glass_pill(
                ctx,
                [row_r[0] + 4.0, row_r[1] + 16.0, 3.0, 22.0],
                1.5,
                accent,
                [0.0; 4],
                0.0,
            );
        } else if hovered {
            draw_glass_pill(
                ctx,
                row_r,
                13.0,
                surface_fill(tokens, 0.09),
                hairline_color(tokens, 0.14),
                0.8,
            );
        }

        // Crisp left app icon (extracted without shortcut arrow) or vector squircle fallback
        let icon_r = [row_r[0] + 15.0, row_r[1] + 10.0, 34.0, 34.0];
        draw_result_icon(
            ctx,
            dwrite,
            d2d_factory,
            icon_r,
            &res.kind,
            tokens,
            accent,
            icon_rgba_cache,
            icon_bmp_cache,
        );

        // Right-side category pill + Enter shortcut keycap on active row
        let show_enter = selected || hovered;
        let (enter_text, enter_w) = match res.kind {
            SearchResultKind::Calculator { .. }
            | SearchResultKind::UnitConversion { .. }
            | SearchResultKind::ClipboardEntry { .. }
            | SearchResultKind::Emoji { .. } => {
                (format!("Enter · {}", tr(lang, "context_menu.copy")), 92.0)
            }
            SearchResultKind::OpenWindow { .. }
            | SearchResultKind::FileEntry { .. }
            | SearchResultKind::Bookmark { .. } => {
                (format!("Enter · {}", tr(lang, "context_menu.open")), 92.0)
            }
            _ => ("Enter".to_string(), 50.0),
        };
        let right_pad = 12.0;
        let badge_w = 50.0;
        let badge_h = 22.0;

        let badge_x = if show_enter {
            let enter_r = [
                row_r[0] + row_r[2] - right_pad - enter_w,
                row_r[1] + (row_h - badge_h) * 0.5,
                enter_w,
                badge_h,
            ];
            draw_glass_pill(
                ctx,
                enter_r,
                7.0,
                surface_fill(tokens, if selected { 0.16 } else { 0.11 }),
                hairline_color(tokens, if selected { 0.28 } else { 0.18 }),
                0.9,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &enter_text,
                enter_r,
                10.5,
                600,
                tokens.text_primary,
            );
            enter_r[0] - badge_w - 8.0
        } else {
            row_r[0] + row_r[2] - right_pad - badge_w
        };

        let badge_r = [badge_x, row_r[1] + (row_h - badge_h) * 0.5, badge_w, badge_h];
        let cat_col = result_category_color(&res.kind, accent);
        let badge_text_col = if selected && tokens.dark {
            [
                (cat_col[0] * 0.35 + 0.65).min(1.0),
                (cat_col[1] * 0.35 + 0.65).min(1.0),
                (cat_col[2] * 0.35 + 0.65).min(1.0),
                0.98,
            ]
        } else {
            cat_col
        };
        draw_glass_pill(
            ctx,
            badge_r,
            7.0,
            [cat_col[0], cat_col[1], cat_col[2], if selected { 0.28 } else { 0.14 }],
            [cat_col[0], cat_col[1], cat_col[2], if selected { 0.45 } else { 0.30 }],
            0.8,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &res.badge,
            badge_r,
            9.5,
            600,
            badge_text_col,
        );

        let text_x = icon_r[0] + icon_r[2] + 13.0;
        let text_w = (badge_r[0] - text_x - 14.0).max(80.0);
        let safe_title = truncate_chars(&res.title, 48);
        let safe_subtitle = truncate_chars(&res.subtitle, 68);
        draw_text(
            ctx,
            dwrite,
            &safe_title,
            [text_x, row_r[1] + 8.5, text_w, 20.0],
            14.0,
            600,
            tokens.text_primary,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            &safe_subtitle,
            [text_x, row_r[1] + 28.5, text_w, 16.0],
            11.5,
            400,
            tokens.text_secondary,
            false,
            false,
        );

        hits.push(HitRect {
            rect: row_r,
            action: ClickTarget::ResultIndex(i),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_result_icon(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    icon_r: [f32; 4],
    kind: &SearchResultKind,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let tint = result_category_color(kind, accent);
    let (fill, rim) = tile_squircle_colors(tokens, [tint[0], tint[1], tint[2]], false);

    match kind {
        SearchResultKind::App { exec_path } => {
            if draw_cached_bitmap_icon(
                ctx,
                inset_rect(icon_r, 1.0),
                exec_path,
                48,
                icon_rgba_cache,
                icon_bmp_cache,
            ) {
                return;
            }
            if exec_path.eq_ignore_ascii_case("wt.exe") {
                draw_terminal_vector_icon(ctx, d2d_factory, icon_r, accent);
            } else if exec_path.eq_ignore_ascii_case("explorer.exe") {
                draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
                draw_folder_icon(ctx, inset_rect(icon_r, 4.0), tint);
            } else {
                draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
                draw_app_icon_fallback(ctx, inset_rect(icon_r, 4.0), tint);
            }
        }
        SearchResultKind::SystemCommand { command_id } if command_id == "settings" => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_brand_mark(ctx, inset_rect(icon_r, 7.0), accent, tokens.specular);
        }
        SearchResultKind::SystemCommand { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_gear_icon(ctx, d2d_factory, inset_rect(icon_r, 4.0), tint);
        }
        SearchResultKind::Calculator { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            // Crisp vector '=' math glyph
            let bw = icon_r[2] * 0.44;
            let bx = icon_r[0] + (icon_r[2] - bw) * 0.5;
            let cy = icon_r[1] + icon_r[3] * 0.5;
            draw_glass_pill(ctx, [bx, cy - 4.2, bw, 2.5], 1.25, tint, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx, cy + 1.7, bw, 2.5], 1.25, tint, [0.0; 4], 0.0);
        }
        SearchResultKind::UnitConversion { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            // Bidirectional conversion bars glyph
            let bw = icon_r[2] * 0.42;
            let bx = icon_r[0] + (icon_r[2] - bw) * 0.5;
            let cy = icon_r[1] + icon_r[3] * 0.5;
            draw_glass_pill(ctx, [bx, cy - 5.0, bw, 2.4], 1.2, tint, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx + bw - 3.6, cy - 7.0, 3.6, 6.2], 1.4, tint, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx, cy + 2.6, bw, 2.4], 1.2, tint, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx, cy + 0.8, 3.6, 6.2], 1.4, tint, [0.0; 4], 0.0);
        }
        SearchResultKind::OpenWindow { exe_path, .. } => {
            if !exe_path.is_empty()
                && draw_cached_bitmap_icon(
                    ctx,
                    inset_rect(icon_r, 1.0),
                    exe_path,
                    48,
                    icon_rgba_cache,
                    icon_bmp_cache,
                )
            {
                // Small active-window indicator dot in bottom-right corner
                draw_glass_pill(
                    ctx,
                    [icon_r[0] + icon_r[2] - 8.5, icon_r[1] + icon_r[3] - 8.5, 7.5, 7.5],
                    3.75,
                    tint,
                    [0.0, 0.0, 0.0, 0.45],
                    1.0,
                );
                return;
            }
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            let frame = inset_rect(icon_r, 7.0);
            draw_glass_pill(ctx, frame, 4.0, [0.0; 4], tint, 1.4);
            draw_glass_pill(
                ctx,
                [frame[0] + 1.5, frame[1] + 2.0, frame[2] - 3.0, 3.2],
                1.4,
                tint,
                [0.0; 4],
                0.0,
            );
        }
        SearchResultKind::FileEntry { is_dir, .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            if *is_dir {
                draw_folder_icon(ctx, inset_rect(icon_r, 4.0), tint);
            } else {
                let doc = [icon_r[0] + 9.0, icon_r[1] + 6.5, icon_r[2] - 18.0, icon_r[3] - 13.0];
                draw_glass_pill(ctx, doc, 3.0, [0.0; 4], tint, 1.4);
                draw_glass_pill(
                    ctx,
                    [doc[0] + 3.2, doc[1] + 6.0, doc[2] - 6.4, 1.8],
                    0.9,
                    tint,
                    [0.0; 4],
                    0.0,
                );
                draw_glass_pill(
                    ctx,
                    [doc[0] + 3.2, doc[1] + 10.5, (doc[2] - 9.0).max(4.0), 1.8],
                    0.9,
                    tint,
                    [0.0; 4],
                    0.0,
                );
            }
        }
        SearchResultKind::ClipboardEntry { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            let board = [icon_r[0] + 9.0, icon_r[1] + 8.0, icon_r[2] - 18.0, icon_r[3] - 14.5];
            draw_glass_pill(ctx, board, 3.2, [0.0; 4], tint, 1.4);
            let clip_w = (board[2] * 0.56).max(6.0);
            draw_glass_pill(
                ctx,
                [board[0] + (board[2] - clip_w) * 0.5, board[1] - 2.2, clip_w, 4.0],
                1.8,
                tint,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [board[0] + 3.2, board[1] + 6.2, board[2] - 6.4, 1.7],
                0.85,
                tint,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [board[0] + 3.2, board[1] + 10.2, (board[2] - 8.8).max(4.0), 1.7],
                0.85,
                tint,
                [0.0; 4],
                0.0,
            );
        }
        SearchResultKind::Emoji { glyph, .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_text_centered(ctx, dwrite, glyph, icon_r, 18.0, 500, tokens.text_primary);
        }
        SearchResultKind::Bookmark { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            let rib = [
                icon_r[0] + 10.5,
                icon_r[1] + 7.5,
                icon_r[2] - 21.0,
                icon_r[3] - 15.0,
            ];
            draw_glass_pill(ctx, rib, 2.5, [0.0; 4], tint, 1.5);
            draw_glass_pill(
                ctx,
                [rib[0] + 3.0, rib[1] + 4.5, rib[2] - 6.0, 2.0],
                1.0,
                tint,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [rib[0] + 3.0, rib[1] + 9.0, rib[2] - 6.0, 2.0],
                1.0,
                tint,
                [0.0; 4],
                0.0,
            );
        }
        SearchResultKind::QuickAction { command } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            let cx = icon_r[0] + icon_r[2] * 0.5;
            let cy = icon_r[1] + icon_r[3] * 0.5;
            match command {
                QuickCommand::StartTimer { .. } => {
                    let dial = inset_rect(icon_r, 8.0);
                    draw_glass_pill(ctx, dial, dial[2] * 0.5, [0.0; 4], tint, 1.5);
                    draw_glass_pill(ctx, [cx - 1.0, cy - 5.5, 2.0, 6.2], 1.0, tint, [0.0; 4], 0.0);
                    draw_glass_pill(ctx, [cx - 0.5, cy - 1.0, 5.2, 2.0], 1.0, tint, [0.0; 4], 0.0);
                }
                QuickCommand::AddTodo(_) => {
                    let box_r = inset_rect(icon_r, 8.5);
                    draw_glass_pill(ctx, box_r, 4.0, [0.0; 4], tint, 1.5);
                    draw_glass_pill(ctx, [cx - 4.5, cy - 1.0, 9.0, 2.0], 1.0, tint, [0.0; 4], 0.0);
                    draw_glass_pill(ctx, [cx - 1.0, cy - 4.5, 2.0, 9.0], 1.0, tint, [0.0; 4], 0.0);
                }
                QuickCommand::SwitchAudioDevice(_) => {
                    draw_glass_pill(ctx, [cx - 6.5, cy - 3.0, 3.0, 6.0], 1.5, tint, [0.0; 4], 0.0);
                    draw_glass_pill(ctx, [cx - 1.5, cy - 6.5, 3.0, 13.0], 1.5, tint, [0.0; 4], 0.0);
                    draw_glass_pill(ctx, [cx + 3.5, cy - 4.5, 3.0, 9.0], 1.5, tint, [0.0; 4], 0.0);
                }
                QuickCommand::KillProcess { .. } => {
                    let ring = inset_rect(icon_r, 8.0);
                    draw_glass_pill(ctx, ring, ring[2] * 0.5, [0.0; 4], tint, 1.6);
                    draw_glass_pill(ctx, [cx - 5.0, cy - 1.2, 10.0, 2.4], 1.2, tint, [0.0; 4], 0.0);
                }
                QuickCommand::OpenColorPicker => {
                    let ring = inset_rect(icon_r, 8.0);
                    draw_glass_pill(ctx, ring, ring[2] * 0.5, [0.0; 4], tint, 1.5);
                    let dot = inset_rect(icon_r, 12.5);
                    draw_glass_pill(ctx, dot, dot[2] * 0.5, tint, [0.0; 4], 0.0);
                }
                QuickCommand::ToggleFocusMode => {
                    let outer = inset_rect(icon_r, 7.5);
                    draw_glass_pill(ctx, outer, outer[2] * 0.5, [0.0; 4], tint, 1.5);
                    let inner = inset_rect(icon_r, 11.5);
                    draw_glass_pill(ctx, inner, inner[2] * 0.5, [0.0; 4], tint, 1.3);
                    draw_glass_pill(ctx, [cx - 2.0, cy - 2.0, 4.0, 4.0], 2.0, tint, [0.0; 4], 0.0);
                }
            }
        }
        SearchResultKind::WebSearch { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_external_icon(ctx, d2d_factory, inset_rect(icon_r, 5.0), tint);
        }
    }
}

fn result_category_color(kind: &SearchResultKind, accent: [f32; 4]) -> [f32; 4] {
    match kind {
        SearchResultKind::Calculator { .. } => [0.30, 0.86, 0.68, 0.96],
        SearchResultKind::UnitConversion { .. } => [0.98, 0.72, 0.30, 0.96],
        SearchResultKind::SystemCommand { .. } => accent,
        SearchResultKind::OpenWindow { .. } => [0.34, 0.86, 0.96, 0.96],
        SearchResultKind::App { .. } => [0.46, 0.78, 1.0, 0.96],
        SearchResultKind::FileEntry { is_dir, .. } => {
            if *is_dir {
                [0.96, 0.78, 0.36, 0.96]
            } else {
                [0.54, 0.80, 0.98, 0.96]
            }
        }
        SearchResultKind::ClipboardEntry { .. } => [0.78, 0.58, 0.98, 0.96],
        SearchResultKind::Emoji { .. } => [0.98, 0.78, 0.32, 0.96],
        SearchResultKind::Bookmark { .. } => [0.36, 0.78, 0.98, 0.96],
        SearchResultKind::QuickAction { command } => match command {
            QuickCommand::StartTimer { .. } => [0.98, 0.64, 0.28, 0.96],
            QuickCommand::AddTodo(_) => [0.32, 0.88, 0.62, 0.96],
            QuickCommand::SwitchAudioDevice(_) => [0.44, 0.78, 0.98, 0.96],
            QuickCommand::KillProcess { .. } => [0.98, 0.38, 0.42, 0.96],
            QuickCommand::OpenColorPicker => [0.94, 0.52, 0.86, 0.96],
            QuickCommand::ToggleFocusMode => [0.68, 0.58, 0.98, 0.96],
        },
        SearchResultKind::WebSearch { .. } => [0.64, 0.72, 1.0, 0.96],
    }
}
