use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::config::{LaunchpadSectionKind, LaunchpadTile};
use miniglass_core::i18n::{tr, truncate_chars, Language};
use miniglass_core::{HardwareSnapshot, MediaSnapshot, PowerAction, ThemeTokens};
use miniglass_render::{
    create_bitmap_from_rgba, draw_app_icon_fallback, draw_battery_meter, draw_brand_mark,
    draw_checkbox_icon, draw_close_icon, draw_external_icon, draw_folder_icon, draw_gear_icon,
    draw_glass_pill, draw_hairline_h, draw_music_icon, draw_power_action_icon, draw_power_icon,
    draw_progress_bar, draw_telemetry_icon, draw_terminal_vector_icon, draw_text,
    draw_text_centered, draw_timer_icon, draw_widget_icon, hairline_color, surface_fill,
    PowerGlyph,
};

use crate::apps_index::AppIconCache;
use crate::helpers::{
    draw_text_left_vcentered, draw_text_right_vcentered, format_mm_ss, inset_rect,
    local_time_and_date, point_in_rect,
};
use crate::launchpad::{
    hit_test_section_resize, is_widget_tile, parse_accent_hex, DragTileState, LaunchpadLayoutPlan,
};
use crate::{ClickTarget, HitRect};

pub(crate) fn power_glyph_for(action: PowerAction) -> PowerGlyph {
    match action {
        PowerAction::Lock => PowerGlyph::Lock,
        PowerAction::SwitchUser => PowerGlyph::SwitchUser,
        PowerAction::SignOut => PowerGlyph::SignOut,
        PowerAction::Sleep => PowerGlyph::Sleep,
        PowerAction::Restart => PowerGlyph::Restart,
        PowerAction::ShutDown => PowerGlyph::Power,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_launcher_power_button(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    menu_open: bool,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, rect));
    let r = rect[2].min(rect[3]) * 0.5;
    let fill = if menu_open {
        [accent[0], accent[1], accent[2], 0.24]
    } else if hov {
        surface_fill(tokens, 0.14)
    } else {
        [0.0; 4]
    };
    let border = if menu_open {
        [accent[0], accent[1], accent[2], 0.62]
    } else if hov {
        [accent[0], accent[1], accent[2], 0.36]
    } else {
        hairline_color(tokens, 0.18)
    };
    draw_glass_pill(ctx, rect, r, fill, border, 1.0);
    let icon_col = if menu_open || hov {
        accent
    } else {
        tokens.text_primary
    };
    draw_power_icon(
        ctx,
        d2d_factory,
        [rect[0] + 10.0, rect[1] + 10.0, rect[2] - 20.0, rect[3] - 20.0],
        icon_col,
    );
    hits.push(HitRect {
        rect,
        action: ClickTarget::TogglePowerMenu,
    });
}

fn localized_power_label(lang: Language, action: PowerAction) -> &'static str {
    match action {
        PowerAction::Lock => tr(lang, "power.lock"),
        PowerAction::SwitchUser => tr(lang, "power.switch_user"),
        PowerAction::SignOut => tr(lang, "power.sign_out"),
        PowerAction::Sleep => tr(lang, "power.sleep"),
        PowerAction::Restart => tr(lang, "power.restart"),
        PowerAction::ShutDown => tr(lang, "power.shutdown"),
    }
}

fn localized_section_title<'a>(section_id: &str, title: &'a str, lang: Language) -> &'a str {
    match section_id {
        "widgets" if title.eq_ignore_ascii_case("Widgets") => tr(lang, "settings.tab.widgets"),
        "pinned" if title.eq_ignore_ascii_case("Pinned") || title.eq_ignore_ascii_case("Pinned Apps") => {
            tr(lang, "dock.pinned_apps")
        }
        _ => title,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_launcher_power_popover(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    pending_confirm: Option<PowerAction>,
    lang: Language,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let line = hairline_color(tokens, 0.16);
    draw_glass_pill(ctx, rect, 18.0, [0.0; 4], hairline_color(tokens, 0.22), 1.0);
    hits.push(HitRect {
        rect,
        action: ClickTarget::PowerMenuBackdrop,
    });

    let px = rect[0] + 12.0;
    let pw = (rect[2] - 24.0).max(120.0);
    let py = rect[1] + 12.0;

    draw_text(
        ctx,
        dwrite,
        tr(lang, "power.shutdown"),
        [px, py, pw - 90.0, 18.0],
        12.4,
        600,
        pri,
        false,
        false,
    );
    let user = miniglass_core::current_windows_username();
    draw_text(
        ctx,
        dwrite,
        &user,
        [px + pw - 88.0, py + 1.0, 88.0, 16.0],
        10.0,
        500,
        sec,
        true,
        false,
    );
    draw_hairline_h(ctx, px, py + 24.0, pw, line);

    let mut cy = py + 31.0;
    let row_h = 37.0;
    let gap = 5.0;
    for (idx, action) in PowerAction::all().iter().copied().enumerate() {
        if idx == 3 {
            draw_hairline_h(ctx, px + 2.0, cy + 2.0, pw - 4.0, line);
            cy += 10.0;
        }
        let rr = [px, cy, pw, row_h];
        let hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, rr));
        if pending_confirm == Some(action) {
            let warn = if action.is_destructive() {
                [0.96, 0.40, 0.44, 1.0]
            } else {
                accent
            };
            draw_glass_pill(
                ctx,
                rr,
                10.0,
                [warn[0], warn[1], warn[2], 0.18],
                [warn[0], warn[1], warn[2], 0.44],
                0.85,
            );
            draw_text(
                ctx,
                dwrite,
                &format!("{}?", localized_power_label(lang, action)),
                [rr[0] + 10.0, rr[1] + 9.0, pw - 126.0, 18.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            let ok_r = [rr[0] + pw - 114.0, rr[1] + 7.0, 56.0, 23.0];
            let ok_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, ok_r));
            draw_glass_pill(
                ctx,
                ok_r,
                7.0,
                [warn[0], warn[1], warn[2], if ok_hov { 0.42 } else { 0.28 }],
                [warn[0], warn[1], warn[2], 0.56],
                0.75,
            );
            draw_text_centered(ctx, dwrite, tr(lang, "common.confirm"), ok_r, 9.5, 600, pri);
            hits.push(HitRect {
                rect: ok_r,
                action: ClickTarget::PowerAction(action),
            });

            let cancel_r = [rr[0] + pw - 54.0, rr[1] + 7.0, 48.0, 23.0];
            let c_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, cancel_r));
            draw_glass_pill(
                ctx,
                cancel_r,
                7.0,
                surface_fill(tokens, if c_hov { 0.16 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(ctx, dwrite, tr(lang, "common.cancel"), cancel_r, 9.4, 500, sec);
            hits.push(HitRect {
                rect: cancel_r,
                action: ClickTarget::CancelPowerConfirm,
            });
        } else {
            let icon_col = if action.is_destructive() && hov {
                [0.98, 0.46, 0.48, 0.98]
            } else if hov {
                accent
            } else {
                pri
            };
            draw_glass_pill(
                ctx,
                rr,
                10.0,
                surface_fill(tokens, if hov { 0.15 } else { 0.07 }),
                if hov {
                    hairline_color(tokens, 0.24)
                } else {
                    line
                },
                0.75,
            );
            draw_power_action_icon(
                ctx,
                d2d_factory,
                [rr[0] + 10.0, rr[1] + 8.5, 20.0, 20.0],
                power_glyph_for(action),
                icon_col,
            );
            draw_text(
                ctx,
                dwrite,
                localized_power_label(lang, action),
                [rr[0] + 38.0, rr[1] + 5.0, pw - 46.0, 15.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                action.subtitle(),
                [rr[0] + 38.0, rr[1] + 20.0, pw - 46.0, 13.0],
                9.2,
                400,
                sec,
                false,
                false,
            );
            hits.push(HitRect {
                rect: rr,
                action: ClickTarget::PowerAction(action),
            });
        }
        cy += row_h + gap;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_launchpad_sections(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    plan: &LaunchpadLayoutPlan,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    edit_mode: bool,
    drag_state: Option<&DragTileState>,
    active_section_drag_id: Option<&str>,
    lang: Language,
    hover_dip: Option<[f32; 2]>,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) {
    if edit_mode {
        let badge_w = ((plan.add_section_btn_rect.map(|r| r[0]).unwrap_or(plan.edit_btn_rect[0])
            - plan.grid_x
            - 12.0)
            .clamp(160.0, 560.0))
        .max(160.0);
        let status_r = [plan.grid_x, plan.edit_btn_rect[1], badge_w, plan.edit_btn_rect[3]];
        draw_glass_pill(
            ctx,
            status_r,
            13.0,
            [accent[0], accent[1], accent[2], 0.14],
            [accent[0], accent[1], accent[2], 0.34],
            0.85,
        );
        draw_text_left_vcentered(
            ctx,
            dwrite,
            "Edit Mode  ·  Drag header to move block · Drag corner/edges to resize · Click tile to edit",
            [status_r[0] + 12.0, status_r[1], status_r[2] - 20.0, status_r[3]],
            11.0,
            600,
            tokens.text_primary,
        );
    }

    // Top Launchpad toolbar: Edit Layout + Add Section (in edit mode)
    let edit_hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, plan.edit_btn_rect));
    let (edit_fill, edit_border, edit_text_col) = if edit_mode {
        (
            [accent[0], accent[1], accent[2], 0.24],
            [accent[0], accent[1], accent[2], 0.56],
            tokens.text_primary,
        )
    } else {
        (
            surface_fill(tokens, if edit_hovered { 0.14 } else { 0.07 }),
            hairline_color(tokens, if edit_hovered { 0.24 } else { 0.14 }),
            tokens.text_secondary,
        )
    };
    draw_glass_pill(ctx, plan.edit_btn_rect, 13.0, edit_fill, edit_border, 0.9);
    draw_text_centered(
        ctx,
        dwrite,
        if edit_mode {
            tr(lang, "common.close")
        } else {
            tr(lang, "widgets.edit_mode")
        },
        plan.edit_btn_rect,
        11.0,
        600,
        edit_text_col,
    );
    hits.push(HitRect {
        rect: plan.edit_btn_rect,
        action: ClickTarget::ToggleEditMode,
    });

    if let Some(add_sec_r) = plan.add_section_btn_rect {
        let add_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, add_sec_r));
        draw_glass_pill(
            ctx,
            add_sec_r,
            13.0,
            surface_fill(tokens, if add_hov { 0.16 } else { 0.08 }),
            hairline_color(tokens, if add_hov { 0.28 } else { 0.16 }),
            0.9,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &format!("+ {}", tr(lang, "common.add")),
            add_sec_r,
            11.0,
            600,
            tokens.text_primary,
        );
        hits.push(HitRect {
            rect: add_sec_r,
            action: ClickTarget::AddSection,
        });
    }

    // Clip scrollable sections region above footer
    let clip_rect = D2D_RECT_F {
        left: 0.0,
        top: plan.content_top - 4.0,
        right: dip_w,
        bottom: (dip_h - 34.0).max(plan.content_top + 60.0),
    };
    unsafe {
        ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    for sec in &plan.sections {
        if sec.bounds_rect[1] + sec.bounds_rect[3] < clip_rect.top - 20.0
            || sec.bounds_rect[1] > clip_rect.bottom + 20.0
        {
            continue;
        }

        let is_sec_dragged = active_section_drag_id == Some(sec.section_id.as_str());
        let resize_hov = edit_mode
            && hover_dip.is_some_and(|[hx, hy]| hit_test_section_resize(sec, hx, hy).is_some());
        let (blk_fill, blk_border, blk_bw) = if is_sec_dragged {
            (
                surface_fill(tokens, 0.05),
                [accent[0], accent[1], accent[2], 0.72],
                1.4,
            )
        } else if edit_mode {
            (
                surface_fill(tokens, 0.035),
                if resize_hov {
                    [accent[0], accent[1], accent[2], 0.48]
                } else {
                    hairline_color(tokens, 0.22)
                },
                0.95,
            )
        } else {
            (
                surface_fill(tokens, 0.02),
                hairline_color(tokens, 0.11),
                0.75,
            )
        };
        draw_glass_pill(ctx, sec.bounds_rect, 18.0, blk_fill, blk_border, blk_bw);

        let header_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, sec.header_rect));
        let chevron = if sec.collapsed { ">" } else { "v" };
        let sec_title = truncate_chars(
            localized_section_title(&sec.section_id, &sec.title, lang),
            28,
        );
        let header_label = format!("{}  {} ({})", chevron, sec_title, sec.tiles.len());
        draw_text_left_vcentered(
            ctx,
            dwrite,
            &header_label,
            [
                sec.header_rect[0] + 4.0,
                sec.header_rect[1],
                (sec.header_rect[2] - 90.0).max(100.0),
                sec.header_rect[3],
            ],
            11.5,
            600,
            if header_hov {
                tokens.text_primary
            } else {
                [
                    tokens.text_secondary[0],
                    tokens.text_secondary[1],
                    tokens.text_secondary[2],
                    tokens.text_secondary[3] * 0.90,
                ]
            },
        );
        hits.push(HitRect {
            rect: [
                sec.header_rect[0],
                sec.header_rect[1],
                (sec.header_rect[2] - 86.0).max(100.0),
                sec.header_rect[3],
            ],
            action: ClickTarget::SectionHeader {
                section_id: sec.section_id.clone(),
            },
        });

        if let Some(add_r) = sec.add_btn_rect {
            let add_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, add_r));
            draw_glass_pill(
                ctx,
                add_r,
                11.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if add_hov { 0.28 } else { 0.16 },
                ],
                [accent[0], accent[1], accent[2], 0.42],
                0.8,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &format!("+ {}", tr(lang, "common.add")),
                add_r,
                10.5,
                600,
                tokens.text_primary,
            );
            hits.push(HitRect {
                rect: add_r,
                action: ClickTarget::SectionAddTile {
                    section_id: sec.section_id.clone(),
                },
            });
        }

        if !sec.collapsed {
            let sec_clip = D2D_RECT_F {
                left: sec.bounds_rect[0] + 4.0,
                top: sec.header_rect[1] + sec.header_rect[3] + 2.0,
                right: sec.bounds_rect[0] + sec.bounds_rect[2] - 4.0,
                bottom: (sec.bounds_rect[1] + sec.bounds_rect[3] - 4.0)
                    .max(sec.header_rect[1] + sec.header_rect[3] + 10.0),
            };
            unsafe {
                ctx.PushAxisAlignedClip(&sec_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            let sec_len = sec.tiles.len();
            for item in &sec.tiles {
                let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, item.rect));
                let tile_accent = item
                    .tile
                    .accent_hex
                    .as_deref()
                    .and_then(parse_accent_hex)
                    .unwrap_or(accent);
                let is_dragged = drag_state.is_some_and(|d| {
                    d.active && d.source_section_id == item.section_id && d.source_tile_id == item.tile_id
                });

                match sec.kind {
                    LaunchpadSectionKind::WidgetsStrip => {
                        draw_widget_strip_card(
                            ctx,
                            dwrite,
                            d2d_factory,
                            item.rect,
                            &item.tile,
                            tokens,
                            tile_accent,
                            hw,
                            media,
                            hovered,
                            edit_mode,
                            lang,
                            icon_rgba_cache,
                            icon_bmp_cache,
                        );
                    }
                    LaunchpadSectionKind::TileGrid => {
                        if is_widget_tile(&item.tile) {
                            draw_widget_strip_card(
                                ctx,
                                dwrite,
                                d2d_factory,
                                item.rect,
                                &item.tile,
                                tokens,
                                tile_accent,
                                hw,
                                media,
                                hovered,
                                edit_mode,
                                lang,
                                icon_rgba_cache,
                                icon_bmp_cache,
                            );
                        } else {
                            draw_launchpad_tile_card(
                                ctx,
                                dwrite,
                                d2d_factory,
                                item.rect,
                                &item.tile,
                                tokens,
                                tile_accent,
                                hw,
                                media,
                                hovered,
                                edit_mode,
                                is_dragged,
                                lang,
                                icon_rgba_cache,
                                icon_bmp_cache,
                            );
                        }
                    }
                    LaunchpadSectionKind::ShortcutsBar => {
                        draw_shortcut_chip(
                            ctx,
                            dwrite,
                            d2d_factory,
                            item.rect,
                            &item.tile,
                            tokens,
                            tile_accent,
                            hovered,
                            edit_mode,
                            is_dragged,
                            icon_rgba_cache,
                            icon_bmp_cache,
                        );
                    }
                }

                hits.push(HitRect {
                    rect: item.rect,
                    action: ClickTarget::SectionTile {
                        section_id: item.section_id.clone(),
                        tile_id: item.tile_id.clone(),
                        index_in_section: item.index_in_section,
                        section_len: sec_len,
                    },
                });

                if edit_mode && !is_dragged {
                    let del_r = [
                        item.rect[0] + item.rect[2] - 22.0,
                        item.rect[1] + 5.0,
                        17.0,
                        17.0,
                    ];
                    let del_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, del_r));
                    draw_glass_pill(
                        ctx,
                        del_r,
                        8.5,
                        if del_hov {
                            [0.92, 0.26, 0.28, 0.90]
                        } else {
                            [0.85, 0.24, 0.26, 0.42]
                        },
                        [1.0, 0.55, 0.55, if del_hov { 0.85 } else { 0.45 }],
                        0.85,
                    );
                    draw_close_icon(
                        ctx,
                        d2d_factory,
                        inset_rect(del_r, 4.5),
                        [1.0, 1.0, 1.0, 0.96],
                    );
                    hits.push(HitRect {
                        rect: del_r,
                        action: ClickTarget::QuickDeleteTile {
                            section_id: item.section_id.clone(),
                            tile_id: item.tile_id.clone(),
                        },
                    });
                }
            }

            if let Some(slot_r) = sec.add_slot_rect {
                let slot_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, slot_r));
                draw_glass_pill(
                    ctx,
                    slot_r,
                    16.0,
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if slot_hov { 0.18 } else { 0.08 },
                    ],
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if slot_hov { 0.65 } else { 0.36 },
                    ],
                    1.0,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &format!("+ {}", tr(lang, "common.add")),
                    slot_r,
                    12.0,
                    600,
                    if slot_hov {
                        tokens.text_primary
                    } else {
                        [accent[0], accent[1], accent[2], 0.95]
                    },
                );
                hits.push(HitRect {
                    rect: slot_r,
                    action: ClickTarget::SectionAddTile {
                        section_id: sec.section_id.clone(),
                    },
                });
            }
            unsafe {
                ctx.PopAxisAlignedClip();
            }

            if let Some(rh) = sec.resize_handle_rect {
                let rh_hov = hover_dip.is_some_and(|[hx, hy]| {
                    hit_test_section_resize(sec, hx, hy).is_some()
                });
                let grip_col = if is_sec_dragged || rh_hov {
                    [accent[0], accent[1], accent[2], 0.92]
                } else {
                    hairline_color(tokens, 0.42)
                };
                for step in 0..3 {
                    let offset = step as f32 * 4.5;
                    draw_glass_pill(
                        ctx,
                        [
                            rh[0] + 3.0 + offset,
                            rh[1] + rh[3] - 3.5 - offset * 0.4,
                            (10.0 - offset).max(3.0),
                            2.0,
                        ],
                        1.0,
                        grip_col,
                        [0.0; 4],
                        0.0,
                    );
                }
            }
        }
    }

    if let Some(drag) = drag_state.filter(|d| d.active) {
        if let Some(dt) = &drag.drop_target {
            draw_glass_pill(ctx, dt.indicator_rect, 2.0, accent, [0.0; 4], 0.0);
        }
        let ghost = [
            drag.curr_dip[0] - 58.0,
            drag.curr_dip[1] - 20.0,
            116.0,
            40.0,
        ];
        draw_glass_pill(
            ctx,
            ghost,
            14.0,
            [accent[0], accent[1], accent[2], 0.32],
            [1.0, 1.0, 1.0, 0.45],
            1.2,
        );
        let safe_drag_lbl = truncate_chars(&drag.label, 14);
        draw_text_centered(
            ctx,
            dwrite,
            &safe_drag_lbl,
            ghost,
            12.0,
            600,
            tokens.text_primary,
        );
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let hint_col = [
        tokens.text_secondary[0],
        tokens.text_secondary[1],
        tokens.text_secondary[2],
        tokens.text_secondary[3] * 0.72,
    ];
    let hint_text = if edit_mode {
        "Drag tiles to reorder   ·   Click tile to edit   ·   Right-click for options   ·   Esc to exit edit mode"
    } else {
        "Type anywhere to search   ·   Right-click any tile or section to customize   ·   Esc to close"
    };
    draw_text_centered(
        ctx,
        dwrite,
        hint_text,
        [plan.grid_x, (dip_h - 28.0).max(plan.content_top + 40.0), plan.grid_w, 22.0],
        11.5,
        400,
        hint_col,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_strip_card(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tile: &LaunchpadTile,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    hovered: bool,
    edit_mode: bool,
    lang: Language,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let track_col = surface_fill(tokens, 0.10);
    let [cx, cy, card_w, card_h] = rect;

    if hovered || edit_mode {
        let border_col = if edit_mode {
            [accent[0], accent[1], accent[2], if hovered { 0.65 } else { 0.36 }]
        } else {
            hairline_color(tokens, 0.18)
        };
        draw_glass_pill(
            ctx,
            rect,
            18.0,
            surface_fill(tokens, if hovered { 0.07 } else { 0.02 }),
            border_col,
            if edit_mode { 1.1 } else { 0.8 },
        );
    }

    match tile.action.as_str() {
        "widget:clock_calendar" => {
            let (time_str, date_str) = local_time_and_date(lang);
            draw_text(
                ctx,
                dwrite,
                tr(lang, "widgets.clock_calendar"),
                [cx + 18.0, cy + 13.0, card_w - 58.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_timer_icon(
                ctx,
                d2d_factory,
                [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0],
                [accent[0], accent[1], accent[2], 0.88],
            );
            draw_text(
                ctx,
                dwrite,
                &time_str,
                [cx + 18.0, cy + 29.0, card_w - 36.0, 36.0],
                30.0,
                600,
                text_pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &date_str,
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                12.0,
                500,
                text_sec,
                false,
                false,
            );
        }
        "widget:media_player" => {
            let art_r = [cx + 16.0, cy + 15.0, 46.0, 46.0];
            draw_glass_pill(
                ctx,
                art_r,
                12.0,
                [
                    accent[0] * 0.32 + 0.08,
                    accent[1] * 0.32 + 0.10,
                    accent[2] * 0.36 + 0.16,
                    0.72,
                ],
                hairline_color(tokens, 0.22),
                0.9,
            );
            draw_music_icon(
                ctx,
                d2d_factory,
                inset_rect(art_r, 8.0),
                [0.96, 0.98, 1.0, 0.94],
            );
            let meta_x = art_r[0] + art_r[2] + 12.0;
            let meta_w = (cx + card_w - 16.0 - meta_x).max(60.0);
            let media_status = if media.active {
                if media.is_playing {
                    "NOW PLAYING"
                } else {
                    "PAUSED"
                }
            } else {
                "MEDIA READY"
            };
            if media.active && media.is_playing {
                draw_glass_pill(ctx, [meta_x, cy + 16.5, 6.0, 6.0], 3.0, accent, [0.0; 4], 0.0);
            }
            let status_x = if media.active && media.is_playing {
                meta_x + 10.0
            } else {
                meta_x
            };
            draw_text(
                ctx,
                dwrite,
                media_status,
                [status_x, cy + 13.0, meta_w - 56.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.85],
                false,
                false,
            );
            if media.active && media.duration_sec > 0.5 {
                let time_pair = format!(
                    "{} / {}",
                    format_mm_ss(media.position_sec),
                    format_mm_ss(media.duration_sec)
                );
                draw_text(
                    ctx,
                    dwrite,
                    &time_pair,
                    [meta_x, cy + 13.0, meta_w, 14.0],
                    9.5,
                    500,
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.80],
                    true,
                    false,
                );
            }
            let m_title = if media.active && !media.title.is_empty() {
                truncate_chars(&media.title, 26)
            } else {
                tr(lang, "widgets.no_media").to_string()
            };
            let m_artist = if media.active && !media.artist.is_empty() {
                truncate_chars(&media.artist, 26)
            } else {
                tr(lang, "widgets.media_player").to_string()
            };
            draw_text(
                ctx,
                dwrite,
                &m_title,
                [meta_x, cy + 29.0, meta_w, 20.0],
                13.5,
                600,
                text_pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &m_artist,
                [meta_x, cy + 49.0, meta_w, 16.0],
                11.5,
                400,
                text_sec,
                false,
                false,
            );
            draw_progress_bar(
                ctx,
                [cx + 16.0, cy + 75.0, card_w - 32.0, 4.0],
                media.progress(),
                track_col,
                accent,
            );
        }
        "widget:system_monitor" => {
            draw_text(
                ctx,
                dwrite,
                tr(lang, "widgets.system_monitor"),
                [cx + 18.0, cy + 13.0, card_w - 86.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            if let Some(temp) = hw.gpu_temp_c {
                let temp_pill = [cx + card_w - 60.0, cy + 11.0, 44.0, 18.0];
                draw_glass_pill(
                    ctx,
                    temp_pill,
                    9.0,
                    [accent[0], accent[1], accent[2], 0.16],
                    [accent[0], accent[1], accent[2], 0.30],
                    0.75,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &format!("{temp}°C"),
                    temp_pill,
                    10.0,
                    600,
                    accent,
                );
            } else {
                draw_telemetry_icon(ctx, [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0], accent);
            }
            let (third_label, third_pct) = if let Some(gpu) = hw.gpu_percent {
                ("GPU", gpu)
            } else {
                ("DISK", hw.disk_percent)
            };
            let rows = [
                ("CPU", hw.cpu_percent, accent),
                (
                    "RAM",
                    hw.ram_percent,
                    [
                        (accent[0] * 0.65 + 0.25).min(1.0),
                        (accent[1] * 0.85 + 0.12).min(1.0),
                        (accent[2] * 0.90 + 0.08).min(1.0),
                        0.92,
                    ],
                ),
                (
                    third_label,
                    third_pct,
                    [(accent[0] * 0.40 + 0.20).min(1.0), 0.84, 0.76, 0.92],
                ),
            ];
            for (idx, (label, pct, bar_col)) in rows.iter().enumerate() {
                let ry = cy + 34.0 + idx as f32 * 19.0;
                draw_text_left_vcentered(
                    ctx,
                    dwrite,
                    label,
                    [cx + 18.0, ry, 34.0, 16.0],
                    10.5,
                    600,
                    text_sec,
                );
                let bar_x = cx + 54.0;
                let bar_w = (card_w - 108.0).max(40.0);
                draw_progress_bar(
                    ctx,
                    [bar_x, ry + 6.0, bar_w, 4.0],
                    (pct / 100.0).clamp(0.0, 1.0),
                    track_col,
                    *bar_col,
                );
                draw_text_right_vcentered(
                    ctx,
                    dwrite,
                    &format!("{:>2.0}%", pct.clamp(0.0, 100.0)),
                    [cx + card_w - 52.0, ry, 34.0, 16.0],
                    11.0,
                    600,
                    text_pri,
                );
            }
        }
        "widget:weather" => {
            draw_text(
                ctx,
                dwrite,
                "WEATHER PREVIEW",
                [cx + 18.0, cy + 13.0, card_w - 60.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_glass_pill(
                ctx,
                [cx + card_w - 36.0, cy + 13.0, 18.0, 18.0],
                9.0,
                [1.0, 0.80, 0.28, 0.88],
                [1.0, 0.92, 0.65, 0.50],
                1.0,
            );
            draw_text(
                ctx,
                dwrite,
                "22°C",
                [cx + 18.0, cy + 30.0, card_w - 36.0, 34.0],
                28.0,
                600,
                text_pri,
                false,
                false,
            );
            let sub = tile.subtitle.as_deref().unwrap_or("Partly Cloudy · Live Dock Sync");
            draw_text(
                ctx,
                dwrite,
                sub,
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                11.5,
                500,
                text_sec,
                false,
                false,
            );
        }
        "widget:alarm_stopwatch" | "widget:timer" => {
            let (_, date_str) = local_time_and_date(lang);
            draw_text(
                ctx,
                dwrite,
                tr(lang, "widgets.alarm_stopwatch"),
                [cx + 18.0, cy + 13.0, card_w - 60.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_timer_icon(ctx, d2d_factory, [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0], accent);
            draw_text(
                ctx,
                dwrite,
                "00:00",
                [cx + 18.0, cy + 30.0, card_w - 36.0, 34.0],
                28.0,
                600,
                text_pri,
                false,
                false,
            );
            let sub = tile.subtitle.as_deref().unwrap_or(&date_str);
            draw_text(
                ctx,
                dwrite,
                sub,
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                11.5,
                500,
                text_sec,
                false,
                false,
            );
        }
        "widget:calculator" => {
            draw_text(
                ctx,
                dwrite,
                tr(lang, "widgets.calculator"),
                [cx + 18.0, cy + 13.0, card_w - 86.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            let pad_x = cx + card_w - 64.0;
            let pad_y = cy + 16.0;
            for row in 0..3 {
                for col in 0..3 {
                    let kr = [pad_x + col as f32 * 16.0, pad_y + row as f32 * 16.0, 12.0, 12.0];
                    let is_op = col == 2 || (row == 2 && col == 1);
                    let kfill = if is_op {
                        [accent[0], accent[1], accent[2], 0.36]
                    } else {
                        surface_fill(tokens, 0.14)
                    };
                    draw_glass_pill(ctx, kr, 4.0, kfill, hairline_color(tokens, 0.16), 0.7);
                }
            }
            let disp_w = (card_w - 92.0).max(76.0);
            let disp_r = [cx + 16.0, cy + 32.0, disp_w, 34.0];
            draw_glass_pill(
                ctx,
                disp_r,
                10.0,
                surface_fill(tokens, 0.08),
                hairline_color(tokens, 0.16),
                0.8,
            );
            draw_text_right_vcentered(
                ctx,
                dwrite,
                "0",
                [disp_r[0] + 8.0, disp_r[1], disp_r[2] - 18.0, disp_r[3]],
                20.0,
                600,
                text_pri,
            );
            draw_text(
                ctx,
                dwrite,
                "Click to open · Math in Search",
                [cx + 18.0, cy + 72.0, card_w - 36.0, 16.0],
                11.0,
                500,
                text_sec,
                false,
                false,
            );
        }
        "widget:todo_notes" => {
            draw_text(
                ctx,
                dwrite,
                tr(lang, "widgets.todo_notes"),
                [cx + 18.0, cy + 13.0, card_w - 60.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_checkbox_icon(
                ctx,
                d2d_factory,
                [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0],
                true,
                accent,
                hairline_color(tokens, 0.35),
            );
            let rows = [
                (true, "Tasks & Deadlines"),
                (false, "Scratchpad & Quick Notes"),
            ];
            for (idx, (checked, text)) in rows.iter().enumerate() {
                let ry = cy + 35.0 + idx as f32 * 25.0;
                draw_checkbox_icon(
                    ctx,
                    d2d_factory,
                    [cx + 18.0, ry + 1.0, 14.0, 14.0],
                    *checked,
                    accent,
                    hairline_color(tokens, 0.35),
                );
                draw_text_left_vcentered(
                    ctx,
                    dwrite,
                    text,
                    [cx + 38.0, ry, card_w - 54.0, 16.0],
                    11.5,
                    if *checked { 600 } else { 500 },
                    if *checked { text_pri } else { text_sec },
                );
            }
        }
        "widget:battery" => {
            draw_text(
                ctx,
                dwrite,
                tr(lang, "widgets.battery"),
                [cx + 18.0, cy + 13.0, card_w - 86.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            let badge_r = [cx + card_w - 58.0, cy + 11.0, 42.0, 18.0];
            draw_glass_pill(
                ctx,
                badge_r,
                9.0,
                [accent[0], accent[1], accent[2], 0.16],
                [accent[0], accent[1], accent[2], 0.32],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "LIVE", badge_r, 9.5, 600, accent);

            let meter_r = [cx + 18.0, cy + 38.0, 38.0, 19.0];
            draw_battery_meter(
                ctx,
                d2d_factory,
                meter_r,
                100,
                false,
                false,
                20,
                10,
                tokens,
                accent,
                1.0,
            );
            draw_text(
                ctx,
                dwrite,
                "Peripherals",
                [cx + 66.0, cy + 33.0, card_w - 82.0, 28.0],
                19.0,
                600,
                text_pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                "Click to view battery levels",
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                11.5,
                500,
                text_sec,
                false,
                false,
            );
        }
        _ => {
            let icon_r = [cx + 16.0, cy + (card_h - 46.0) * 0.5, 46.0, 46.0];
            draw_launchpad_tile_icon(
                ctx,
                d2d_factory,
                icon_r,
                12.0,
                &tile.action,
                &tile.tile_kind,
                tile.icon_path.as_deref(),
                tokens,
                accent,
                hovered,
                icon_rgba_cache,
                icon_bmp_cache,
            );
            let tx = icon_r[0] + icon_r[2] + 12.0;
            let tw = (cx + card_w - 14.0 - tx).max(50.0);
            let safe_lbl = truncate_chars(&tile.label, 24);
            draw_text(
                ctx,
                dwrite,
                &safe_lbl,
                [tx, cy + 26.0, tw, 22.0],
                14.0,
                600,
                text_pri,
                false,
                false,
            );
            let sub = tile.subtitle.as_deref().unwrap_or(&tile.tile_kind);
            draw_text(
                ctx,
                dwrite,
                sub,
                [tx, cy + 50.0, tw, 18.0],
                11.5,
                400,
                text_sec,
                false,
                false,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_launchpad_tile_card(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    tr: [f32; 4],
    tile: &LaunchpadTile,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    hovered: bool,
    edit_mode: bool,
    is_dragged: bool,
    lang: Language,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let icon_sz = 62.0f32;
    let icon_radius = icon_sz * 0.24;
    let [tx, ty, tile_w, _tile_h] = tr;

    if hovered || edit_mode {
        let hover_fill = if is_dragged {
            surface_fill(tokens, 0.04)
        } else if tokens.oled_pure {
            [accent[0], accent[1], accent[2], if hovered { 0.14 } else { 0.06 }]
        } else {
            [
                surface_fill(tokens, 0.08)[0] * 0.5 + accent[0] * 0.5,
                surface_fill(tokens, 0.08)[1] * 0.5 + accent[1] * 0.5,
                surface_fill(tokens, 0.08)[2] * 0.5 + accent[2] * 0.5,
                if hovered { 0.18 } else { 0.07 },
            ]
        };
        let border = if edit_mode {
            [accent[0], accent[1], accent[2], if hovered { 0.55 } else { 0.24 }]
        } else {
            [0.0; 4]
        };
        draw_glass_pill(ctx, tr, 20.0, hover_fill, border, if edit_mode { 0.9 } else { 0.0 });
    }

    let lift = if hovered && !is_dragged { -3.5 } else { 0.0 };
    let icon_r = [
        tx + (tile_w - icon_sz) * 0.5,
        ty + 10.0 + lift,
        icon_sz,
        icon_sz,
    ];

    draw_launchpad_tile_icon(
        ctx,
        d2d_factory,
        icon_r,
        icon_radius,
        &tile.action,
        &tile.tile_kind,
        tile.icon_path.as_deref(),
        tokens,
        accent,
        hovered,
        icon_rgba_cache,
        icon_bmp_cache,
    );

    let label_col = if hovered {
        tokens.text_primary
    } else {
        [
            tokens.text_primary[0],
            tokens.text_primary[1],
            tokens.text_primary[2],
            tokens.text_primary[3] * 0.92,
        ]
    };
    let safe_tile_lbl = truncate_chars(&tile.label, 18);
    draw_text_centered(
        ctx,
        dwrite,
        &safe_tile_lbl,
        [tx + 4.0, ty + 78.0 + lift, tile_w - 8.0, 20.0],
        12.5,
        if hovered { 600 } else { 500 },
        label_col,
    );

    // Optional live subtitle for embedded widget tiles inside TileGrid
    let live_sub = tile.subtitle.clone().or_else(|| match tile.action.as_str() {
        "widget:clock_calendar" => Some(local_time_and_date(lang).0),
        "widget:system_monitor" => Some(format!("CPU {:.0}%", hw.cpu_percent)),
        "widget:media_player" if media.active && !media.title.is_empty() => {
            Some(truncate_chars(&media.title, 18))
        }
        _ => None,
    });
    if let Some(sub) = live_sub {
        draw_text_centered(
            ctx,
            dwrite,
            &sub,
            [tx + 4.0, ty + 95.0 + lift, tile_w - 8.0, 14.0],
            10.0,
            400,
            tokens.text_secondary,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shortcut_chip(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    r: [f32; 4],
    tile: &LaunchpadTile,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hovered: bool,
    edit_mode: bool,
    is_dragged: bool,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let border = if edit_mode {
        [accent[0], accent[1], accent[2], if hovered { 0.65 } else { 0.34 }]
    } else if hovered {
        [accent[0], accent[1], accent[2], 0.40]
    } else {
        hairline_color(tokens, 0.14)
    };
    let fill = if is_dragged {
        surface_fill(tokens, 0.03)
    } else if hovered {
        [accent[0], accent[1], accent[2], 0.14]
    } else {
        surface_fill(tokens, 0.04)
    };
    draw_glass_pill(ctx, r, 14.0, fill, border, 0.9);

    let icon_r = [r[0] + 10.0, r[1] + (r[3] - 26.0) * 0.5, 26.0, 26.0];
    draw_launchpad_tile_icon(
        ctx,
        d2d_factory,
        icon_r,
        7.5,
        &tile.action,
        &tile.tile_kind,
        tile.icon_path.as_deref(),
        tokens,
        accent,
        hovered,
        icon_rgba_cache,
        icon_bmp_cache,
    );

    let text_x = icon_r[0] + icon_r[2] + 10.0;
    let text_w = (r[0] + r[2] - 10.0 - text_x).max(40.0);
    let safe_chip_lbl = truncate_chars(&tile.label, 24);
    draw_text_left_vcentered(
        ctx,
        dwrite,
        &safe_chip_lbl,
        [text_x, r[1], text_w, r[3]],
        12.5,
        if hovered { 600 } else { 500 },
        tokens.text_primary,
    );
}

pub(crate) fn draw_cached_bitmap_icon(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    target: &str,
    preferred_size: i32,
    rgba_cache: &mut AppIconCache,
    bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) -> bool {
    let key = format!("{}@{preferred_size}", target.trim());
    if !bmp_cache.contains_key(&key) {
        let bmp = rgba_cache
            .get_or_extract(target, preferred_size)
            .and_then(|icon| create_bitmap_from_rgba(ctx, icon.width, icon.height, &icon.rgba));
        bmp_cache.insert(key.clone(), bmp);
    }
    if let Some(bmp) = bmp_cache.get(&key).and_then(|v| v.as_ref()) {
        unsafe {
            ctx.DrawBitmap(
                bmp,
                Some(&D2D_RECT_F {
                    left: rect[0],
                    top: rect[1],
                    right: rect[0] + rect[2],
                    bottom: rect[1] + rect[3],
                }),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_launchpad_tile_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    icon_r: [f32; 4],
    radius: f32,
    action: &str,
    tile_kind: &str,
    icon_path: Option<&str>,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hovered: bool,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    if let Some(custom_path) = icon_path.filter(|p| !p.trim().is_empty()) {
        if draw_cached_bitmap_icon(
            ctx,
            inset_rect(icon_r, 3.0),
            custom_path,
            64,
            icon_rgba_cache,
            icon_bmp_cache,
        ) {
            return;
        }
    }

    if matches!(tile_kind, "app" | "shortcut")
        && draw_cached_bitmap_icon(
            ctx,
            inset_rect(icon_r, 3.0),
            action,
            64,
            icon_rgba_cache,
            icon_bmp_cache,
        )
    {
        return;
    }

    if action.eq_ignore_ascii_case("wt.exe") {
        draw_terminal_vector_icon(ctx, d2d_factory, icon_r, accent);
        return;
    }

    let tint_rgb = match action {
        "widget:clock_calendar" => [0.24, 0.54, 0.94],
        "widget:media_player" => [0.46, 0.44, 0.96],
        "widget:system_monitor" => [0.18, 0.72, 0.78],
        "miniglass://settings" => [accent[0], accent[1], accent[2]],
        a if a.eq_ignore_ascii_case("explorer.exe") => [0.26, 0.64, 0.98],
        _ => [accent[0], accent[1], accent[2]],
    };

    let (squircle_fill, squircle_rim) = tile_squircle_colors(tokens, tint_rgb, hovered);
    draw_glass_pill(ctx, icon_r, radius, squircle_fill, squircle_rim, 1.0);

    // Subtle upper specular sheen inside icon squircle (gentle on OLED)
    if !tokens.oled_pure {
        draw_glass_pill(
            ctx,
            [
                icon_r[0] + 4.0,
                icon_r[1] + 2.5,
                icon_r[2] - 8.0,
                icon_r[3] * 0.42,
            ],
            radius * 0.65,
            [1.0, 1.0, 1.0, if tokens.dark { 0.06 } else { 0.16 }],
            [0.0; 4],
            0.0,
        );
    }

    let glyph_col = if tokens.dark {
        [
            (accent[0] * 0.45 + 0.55).min(1.0),
            (accent[1] * 0.45 + 0.55).min(1.0),
            1.0,
            0.96,
        ]
    } else {
        accent
    };

    match action {
        "widget:clock_calendar" => {
            draw_timer_icon(ctx, d2d_factory, inset_rect(icon_r, 8.0), glyph_col);
        }
        "widget:media_player" => {
            draw_music_icon(ctx, d2d_factory, inset_rect(icon_r, 9.0), glyph_col);
        }
        "widget:system_monitor" => {
            draw_telemetry_icon(ctx, inset_rect(icon_r, 8.0), glyph_col);
        }
        "miniglass://settings" => {
            draw_brand_mark(ctx, inset_rect(icon_r, 13.0), accent, tokens.specular);
        }
        a if a.eq_ignore_ascii_case("explorer.exe") => {
            draw_folder_icon(ctx, inset_rect(icon_r, 7.0), glyph_col);
        }
        _ => match tile_kind {
            "widget" => draw_widget_icon(ctx, inset_rect(icon_r, 9.0), glyph_col),
            "command" => draw_gear_icon(ctx, d2d_factory, inset_rect(icon_r, 9.0), glyph_col),
            "url" => draw_external_icon(ctx, d2d_factory, inset_rect(icon_r, 10.0), glyph_col),
            _ => draw_app_icon_fallback(ctx, inset_rect(icon_r, 8.0), glyph_col),
        },
    }
}

pub(crate) fn tile_squircle_colors(
    tokens: &ThemeTokens,
    tint_rgb: [f32; 3],
    hovered: bool,
) -> ([f32; 4], [f32; 4]) {
    let boost = if hovered { 0.08 } else { 0.0 };
    if tokens.oled_pure {
        (
            [
                tint_rgb[0] * 0.24 + 0.03,
                tint_rgb[1] * 0.24 + 0.03,
                tint_rgb[2] * 0.24 + 0.05,
                0.76 + boost,
            ],
            [1.0, 1.0, 1.0, if hovered { 0.22 } else { 0.12 }],
        )
    } else if tokens.dark {
        (
            [
                tint_rgb[0] * 0.34 + 0.08,
                tint_rgb[1] * 0.34 + 0.11,
                tint_rgb[2] * 0.36 + 0.16,
                0.68 + boost,
            ],
            [1.0, 1.0, 1.0, if hovered { 0.30 } else { 0.19 }],
        )
    } else {
        (
            [
                tint_rgb[0] * 0.22 + 0.72,
                tint_rgb[1] * 0.22 + 0.76,
                tint_rgb[2] * 0.24 + 0.80,
                0.82 + boost,
            ],
            [0.08, 0.12, 0.20, if hovered { 0.22 } else { 0.13 }],
        )
    }
}
