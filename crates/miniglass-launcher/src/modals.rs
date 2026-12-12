use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{PowerAction, ThemeTokens};
use miniglass_render::{
    d2d_color, draw_app_icon_fallback, draw_brand_mark, draw_close_icon, draw_external_icon,
    draw_gear_icon, draw_glass_pill, draw_hairline_h, draw_music_icon, draw_power_action_icon,
    draw_search_icon, draw_telemetry_icon, draw_text, draw_text_centered, draw_timer_icon,
    draw_widget_icon, hairline_color, surface_fill,
};

use crate::apps_index::{AppIconCache, IndexedApp};
use crate::helpers::{draw_text_left_vcentered, filter_apps, inset_rect, point_in_rect};
use crate::launchpad::{
    parse_accent_hex, quick_shortcut_presets, AddTileStep, LaunchpadModal, ModalMode,
    TileWizardKind, ACCENT_SWATCHES, SYSTEM_ACTION_PRESETS, WIDGET_PRESETS,
};
use crate::render_launchpad::{draw_cached_bitmap_icon, power_glyph_for};
use crate::{ClickTarget, HitRect};

pub(crate) fn modal_rect_dip(dip_w: f32, dip_h: f32, modal: &LaunchpadModal) -> [f32; 4] {
    let (target_w, target_h): (f32, f32) = match &modal.mode {
        ModalMode::RenameSection { .. } => (440.0, 184.0),
        ModalMode::EditTile { .. } => (500.0, 368.0),
        ModalMode::AddTile {
            step: AddTileStep::ChooseKind,
            ..
        } => (580.0, 386.0),
        ModalMode::AddTile {
            step: AddTileStep::Pick(_),
            ..
        } => (640.0, 500.0),
    };
    let w = target_w.min((dip_w * 0.90).max(320.0));
    let h = target_h.min((dip_h * 0.86).max(260.0));
    [(dip_w - w) * 0.5, (dip_h - h) * 0.45, w, h]
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_text_input(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    rect: [f32; 4],
    value: &str,
    placeholder: &str,
    active: bool,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    field_idx: usize,
    hits: &mut Vec<HitRect>,
) {
    let border = if active {
        [accent[0], accent[1], accent[2], 0.72]
    } else {
        hairline_color(tokens, 0.18)
    };
    draw_glass_pill(
        ctx,
        rect,
        10.0,
        surface_fill(tokens, if active { 0.14 } else { 0.08 }),
        border,
        if active { 1.15 } else { 0.85 },
    );
    if value.is_empty() {
        draw_text_left_vcentered(
            ctx,
            dwrite,
            placeholder,
            [rect[0] + 14.0, rect[1], (rect[2] - 26.0).max(20.0), rect[3]],
            12.5,
            500,
            [
                tokens.text_secondary[0],
                tokens.text_secondary[1],
                tokens.text_secondary[2],
                tokens.text_secondary[3] * 0.65,
            ],
        );
        if active && caret_on {
            draw_glass_pill(
                ctx,
                [
                    rect[0] + 11.0,
                    rect[1] + 7.0,
                    1.5,
                    (rect[3] - 14.0).max(12.0),
                ],
                0.75,
                accent,
                [0.0; 4],
                0.0,
            );
        }
    } else {
        let disp = if active && caret_on {
            format!("{value}|")
        } else {
            value.to_string()
        };
        draw_text_left_vcentered(
            ctx,
            dwrite,
            &disp,
            [rect[0] + 12.0, rect[1], (rect[2] - 24.0).max(20.0), rect[3]],
            12.5,
            500,
            tokens.text_primary,
        );
    }
    hits.push(HitRect {
        rect,
        action: ClickTarget::ModalField(field_idx),
    });
}

fn draw_wizard_kind_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    kind: TileWizardKind,
    rect: [f32; 4],
    col: [f32; 4],
) {
    match kind {
        TileWizardKind::App => draw_app_icon_fallback(ctx, rect, col),
        TileWizardKind::Widget => draw_widget_icon(ctx, rect, col),
        TileWizardKind::Shortcut => draw_external_icon(ctx, d2d_factory, rect, col),
        TileWizardKind::Action => draw_gear_icon(ctx, d2d_factory, rect, col),
    }
}

fn draw_action_preset_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    action: &str,
    rect: [f32; 4],
    col: [f32; 4],
) {
    if let Some(id) = action.strip_prefix("miniglass://") {
        if let Some(pa) = PowerAction::from_id(id) {
            draw_power_action_icon(ctx, d2d_factory, rect, power_glyph_for(pa), col);
            return;
        }
        match id {
            "settings" => draw_gear_icon(ctx, d2d_factory, rect, col),
            "edit_widgets" => draw_widget_icon(ctx, rect, col),
            "screensaver" => draw_timer_icon(ctx, d2d_factory, rect, col),
            _ => draw_brand_mark(ctx, rect, col, col),
        }
    } else {
        draw_gear_icon(ctx, d2d_factory, rect, col);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_button(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    rect: [f32; 4],
    label: &str,
    primary: bool,
    danger: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    action: ClickTarget,
    hits: &mut Vec<HitRect>,
) {
    let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, rect));
    let (fill, border, text_col) = if danger {
        (
            [0.92, 0.28, 0.30, if hovered { 0.32 } else { 0.18 }],
            [0.95, 0.40, 0.42, if hovered { 0.72 } else { 0.44 }],
            [1.0, 0.80, 0.80, 1.0],
        )
    } else if primary {
        (
            [accent[0], accent[1], accent[2], if hovered { 0.44 } else { 0.28 }],
            [accent[0], accent[1], accent[2], 0.68],
            tokens.text_primary,
        )
    } else {
        (
            surface_fill(tokens, if hovered { 0.18 } else { 0.10 }),
            hairline_color(tokens, if hovered { 0.32 } else { 0.18 }),
            tokens.text_primary,
        )
    };
    draw_glass_pill(ctx, rect, 10.0, fill, border, 0.95);
    draw_text_centered(
        ctx,
        dwrite,
        label,
        rect,
        12.0,
        if primary { 600 } else { 500 },
        text_col,
    );
    hits.push(HitRect { rect, action });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_launchpad_modal(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    modal: &LaunchpadModal,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    lang: Language,
    hover_dip: Option<[f32; 2]>,
    apps: &[IndexedApp],
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) -> f32 {
    unsafe {
        let scrim_col = if tokens.dark {
            [0.0, 0.0, 0.0, 0.60]
        } else {
            [0.04, 0.06, 0.12, 0.38]
        };
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(scrim_col), None) {
            ctx.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: dip_w,
                    bottom: dip_h,
                },
                &brush,
            );
        }
    }

    let mr = modal_rect_dip(dip_w, dip_h, modal);
    let modal_bg = if tokens.oled_pure {
        [0.03, 0.03, 0.04, 0.97]
    } else if tokens.dark {
        [0.08, 0.10, 0.15, 0.95]
    } else {
        [0.96, 0.97, 0.99, 0.96]
    };
    draw_glass_pill(
        ctx,
        mr,
        22.0,
        modal_bg,
        hairline_color(tokens, 0.24),
        1.15,
    );
    hits.push(HitRect {
        rect: mr,
        action: ClickTarget::ModalNoop,
    });

    let close_r = [mr[0] + mr[2] - 46.0, mr[1] + 18.0, 28.0, 28.0];
    let close_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, close_r));
    draw_glass_pill(
        ctx,
        close_r,
        14.0,
        surface_fill(tokens, if close_hov { 0.18 } else { 0.08 }),
        hairline_color(tokens, if close_hov { 0.30 } else { 0.14 }),
        0.8,
    );
    draw_close_icon(
        ctx,
        d2d_factory,
        inset_rect(close_r, 8.0),
        tokens.text_secondary,
    );
    hits.push(HitRect {
        rect: close_r,
        action: ClickTarget::ModalCancel,
    });

    match &modal.mode {
        ModalMode::RenameSection { .. } => {
            draw_text(
                ctx,
                dwrite,
                "Rename Section",
                [mr[0] + 22.0, mr[1] + 20.0, mr[2] - 80.0, 24.0],
                16.0,
                600,
                tokens.text_primary,
                false,
                false,
            );
            let fx = mr[0] + 22.0;
            let fw = mr[2] - 44.0;
            draw_text(
                ctx,
                dwrite,
                "Section Title",
                [fx, mr[1] + 58.0, fw, 15.0],
                11.0,
                500,
                tokens.text_secondary,
                false,
                false,
            );
            draw_modal_text_input(
                ctx,
                dwrite,
                [fx, mr[1] + 76.0, fw, 34.0],
                &modal.label,
                "e.g. Work Apps, Quick Tools...",
                true,
                caret_on,
                tokens,
                accent,
                0,
                hits,
            );
            let btn_y = mr[1] + mr[3] - 48.0;
            draw_modal_button(
                ctx,
                dwrite,
                [mr[0] + mr[2] - 196.0, btn_y, 84.0, 30.0],
                tr(lang, "common.cancel"),
                false,
                false,
                tokens,
                accent,
                hover_dip,
                ClickTarget::ModalCancel,
                hits,
            );
            draw_modal_button(
                ctx,
                dwrite,
                [mr[0] + mr[2] - 104.0, btn_y, 82.0, 30.0],
                tr(lang, "common.save"),
                true,
                false,
                tokens,
                accent,
                hover_dip,
                ClickTarget::ModalSave,
                hits,
            );
            0.0
        }
        ModalMode::EditTile { .. } => {
            draw_modal_edit_tile(
                ctx,
                dwrite,
                d2d_factory,
                mr,
                modal,
                caret_on,
                tokens,
                accent,
                hover_dip,
                hits,
            );
            0.0
        }
        ModalMode::AddTile {
            section_title,
            step: AddTileStep::ChooseKind,
            replace_tile_id,
            ..
        } => {
            draw_modal_choose_kind(
                ctx,
                dwrite,
                d2d_factory,
                mr,
                section_title,
                replace_tile_id.is_some(),
                tokens,
                accent,
                hover_dip,
                hits,
            );
            0.0
        }
        ModalMode::AddTile {
            section_title,
            step: AddTileStep::Pick(kind),
            replace_tile_id,
            ..
        } => draw_modal_pick_kind(
            ctx,
            dwrite,
            d2d_factory,
            mr,
            *kind,
            section_title,
            replace_tile_id.is_some(),
            modal,
            caret_on,
            tokens,
            accent,
            lang,
            hover_dip,
            apps,
            icon_rgba_cache,
            icon_bmp_cache,
            hits,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_choose_kind(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    mr: [f32; 4],
    section_title: &str,
    replacing: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let title = if replacing {
        "Replace Tile  ·  Choose Type"
    } else {
        "Add Tile  ·  What would you like to add?"
    };
    draw_text(
        ctx,
        dwrite,
        title,
        [mr[0] + 24.0, mr[1] + 20.0, mr[2] - 150.0, 24.0],
        16.5,
        600,
        tokens.text_primary,
        false,
        false,
    );
    let step_r = [mr[0] + mr[2] - 134.0, mr[1] + 20.0, 78.0, 24.0];
    draw_glass_pill(
        ctx,
        step_r,
        12.0,
        [accent[0], accent[1], accent[2], 0.16],
        [accent[0], accent[1], accent[2], 0.42],
        0.8,
    );
    draw_text_centered(
        ctx,
        dwrite,
        "Step 1 / 2",
        step_r,
        10.5,
        600,
        tokens.text_primary,
    );

    draw_text(
        ctx,
        dwrite,
        &format!("Destination section: {section_title}"),
        [mr[0] + 24.0, mr[1] + 46.0, mr[2] - 48.0, 18.0],
        12.0,
        400,
        tokens.text_secondary,
        false,
        false,
    );

    let pad_x = mr[0] + 24.0;
    let start_y = mr[1] + 78.0;
    let gap = 14.0;
    let card_w = (mr[2] - 48.0 - gap) * 0.5;
    let card_h = 112.0;

    for (idx, kind) in TileWizardKind::ALL.iter().copied().enumerate() {
        let col_i = idx % 2;
        let row_i = idx / 2;
        let card_r = [
            pad_x + col_i as f32 * (card_w + gap),
            start_y + row_i as f32 * (card_h + gap),
            card_w,
            card_h,
        ];
        let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, card_r));
        draw_glass_pill(
            ctx,
            card_r,
            16.0,
            if hovered {
                [accent[0], accent[1], accent[2], 0.20]
            } else {
                surface_fill(tokens, 0.08)
            },
            if hovered {
                [accent[0], accent[1], accent[2], 0.65]
            } else {
                hairline_color(tokens, 0.18)
            },
            if hovered { 1.15 } else { 0.9 },
        );

        let icon_box = [card_r[0] + 16.0, card_r[1] + 18.0, 44.0, 44.0];
        draw_glass_pill(
            ctx,
            icon_box,
            12.0,
            [accent[0], accent[1], accent[2], if hovered { 0.30 } else { 0.18 }],
            [accent[0], accent[1], accent[2], 0.45],
            0.85,
        );
        draw_wizard_kind_icon(
            ctx,
            d2d_factory,
            kind,
            inset_rect(icon_box, 10.0),
            tokens.text_primary,
        );

        let key_badge = [card_r[0] + card_r[2] - 32.0, card_r[1] + 14.0, 20.0, 20.0];
        draw_glass_pill(
            ctx,
            key_badge,
            6.0,
            surface_fill(tokens, 0.10),
            hairline_color(tokens, 0.16),
            0.7,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &format!("{}", idx + 1),
            key_badge,
            10.5,
            600,
            tokens.text_secondary,
        );

        let text_x = icon_box[0] + icon_box[2] + 14.0;
        let text_w = (card_r[0] + card_r[2] - 14.0 - text_x).max(60.0);
        draw_text(
            ctx,
            dwrite,
            kind.title(),
            [text_x, card_r[1] + 18.0, (text_w - 26.0).max(40.0), 22.0],
            14.5,
            600,
            tokens.text_primary,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            kind.subtitle(),
            [text_x, card_r[1] + 44.0, text_w, 54.0],
            11.5,
            400,
            tokens.text_secondary,
            true,
            false,
        );

        hits.push(HitRect {
            rect: card_r,
            action: ClickTarget::ModalSelectKind(kind),
        });
    }

    draw_text_centered(
        ctx,
        dwrite,
        "Click a category or press 1-4  ·  Esc to cancel",
        [mr[0] + 24.0, mr[1] + mr[3] - 36.0, mr[2] - 48.0, 20.0],
        11.5,
        400,
        tokens.text_secondary,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_pick_kind(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    mr: [f32; 4],
    kind: TileWizardKind,
    section_title: &str,
    replacing: bool,
    modal: &LaunchpadModal,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    lang: Language,
    hover_dip: Option<[f32; 2]>,
    apps: &[IndexedApp],
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) -> f32 {
    let back_r = [mr[0] + 22.0, mr[1] + 18.0, 72.0, 28.0];
    let back_lbl = format!("< {}", tr(lang, "common.back"));
    draw_modal_button(
        ctx,
        dwrite,
        back_r,
        &back_lbl,
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalBack,
        hits,
    );

    draw_text(
        ctx,
        dwrite,
        kind.step2_title(),
        [mr[0] + 106.0, mr[1] + 20.0, mr[2] - 246.0, 24.0],
        16.0,
        600,
        tokens.text_primary,
        false,
        false,
    );

    let step_r = [mr[0] + mr[2] - 134.0, mr[1] + 20.0, 78.0, 24.0];
    draw_glass_pill(
        ctx,
        step_r,
        12.0,
        [accent[0], accent[1], accent[2], 0.16],
        [accent[0], accent[1], accent[2], 0.42],
        0.8,
    );
    draw_text_centered(
        ctx,
        dwrite,
        "Step 2 / 2",
        step_r,
        10.5,
        600,
        tokens.text_primary,
    );

    draw_text(
        ctx,
        dwrite,
        &format!("Adding to: {section_title}"),
        [mr[0] + 22.0, mr[1] + 50.0, mr[2] - 44.0, 16.0],
        11.5,
        400,
        tokens.text_secondary,
        false,
        false,
    );

    match kind {
        TileWizardKind::App => draw_modal_pick_app(
            ctx,
            dwrite,
            d2d_factory,
            mr,
            modal,
            caret_on,
            tokens,
            accent,
            hover_dip,
            apps,
            icon_rgba_cache,
            icon_bmp_cache,
            hits,
        ),
        TileWizardKind::Widget => {
            draw_modal_pick_widget(ctx, dwrite, d2d_factory, mr, modal, tokens, accent, hover_dip, hits)
        }
        TileWizardKind::Action => {
            draw_modal_pick_action(ctx, dwrite, d2d_factory, mr, modal, tokens, accent, hover_dip, hits)
        }
        TileWizardKind::Shortcut => {
            draw_modal_pick_shortcut(
                ctx,
                dwrite,
                mr,
                replacing,
                modal,
                caret_on,
                tokens,
                accent,
                hover_dip,
                hits,
            );
            0.0
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_pick_app(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    mr: [f32; 4],
    modal: &LaunchpadModal,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    apps: &[IndexedApp],
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) -> f32 {
    let fx = mr[0] + 22.0;
    let fw = mr[2] - 44.0;
    let search_r = [fx, mr[1] + 74.0, fw, 36.0];
    draw_glass_pill(
        ctx,
        search_r,
        10.0,
        surface_fill(tokens, 0.13),
        [accent[0], accent[1], accent[2], 0.65],
        1.1,
    );
    draw_search_icon(
        ctx,
        d2d_factory,
        [search_r[0] + 11.0, search_r[1] + 10.0, 16.0, 16.0],
        tokens.text_secondary,
    );
    let text_w = if modal.search_query.is_empty() {
        fw - 46.0
    } else {
        fw - 78.0
    };
    if modal.search_query.is_empty() {
        draw_text_left_vcentered(
            ctx,
            dwrite,
            "Search installed Windows apps...",
            [search_r[0] + 37.0, search_r[1], text_w.max(60.0), search_r[3]],
            13.0,
            500,
            [
                tokens.text_secondary[0],
                tokens.text_secondary[1],
                tokens.text_secondary[2],
                tokens.text_secondary[3] * 0.65,
            ],
        );
        if caret_on {
            draw_glass_pill(
                ctx,
                [search_r[0] + 34.0, search_r[1] + 9.0, 1.5, 18.0],
                0.75,
                accent,
                [0.0; 4],
                0.0,
            );
        }
    } else {
        let disp = if caret_on {
            format!("{}|", modal.search_query)
        } else {
            modal.search_query.clone()
        };
        draw_text_left_vcentered(
            ctx,
            dwrite,
            &disp,
            [search_r[0] + 34.0, search_r[1], text_w.max(60.0), search_r[3]],
            13.0,
            500,
            tokens.text_primary,
        );
    }
    if !modal.search_query.is_empty() {
        let clr_r = [search_r[0] + search_r[2] - 32.0, search_r[1] + 6.0, 24.0, 24.0];
        let clr_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, clr_r));
        draw_glass_pill(
            ctx,
            clr_r,
            12.0,
            surface_fill(tokens, if clr_hov { 0.18 } else { 0.08 }),
            [0.0; 4],
            0.0,
        );
        draw_close_icon(ctx, d2d_factory, inset_rect(clr_r, 7.0), tokens.text_secondary);
        hits.push(HitRect {
            rect: clr_r,
            action: ClickTarget::ModalClearSearch,
        });
    }

    let list_top = mr[1] + 120.0;
    let list_bottom = (mr[1] + mr[3] - 58.0).max(list_top + 60.0);
    let list_h = list_bottom - list_top;

    let filtered = filter_apps(apps, &modal.search_query);
    let cols = 2usize;
    let gap = 10.0f32;
    let card_w = (fw - gap) * 0.5;
    let card_h = 54.0f32;
    let total_rows = filtered.len().div_ceil(cols);
    let content_h = if total_rows == 0 {
        0.0
    } else {
        total_rows as f32 * card_h + (total_rows.saturating_sub(1)) as f32 * gap
    };
    let max_scroll_y = (content_h - list_h).max(0.0);
    let scroll_y = modal.scroll_y.clamp(0.0, max_scroll_y);

    unsafe {
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: fx - 2.0,
                top: list_top,
                right: fx + fw + 2.0,
                bottom: list_bottom,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    if filtered.is_empty() {
        let empty_msg = if apps.is_empty() {
            "Indexing installed Windows apps... or use Browse .exe below."
        } else {
            "No installed apps match that search. Try Browse .exe below."
        };
        draw_text_centered(
            ctx,
            dwrite,
            empty_msg,
            [fx, list_top + 20.0, fw, 50.0],
            12.5,
            400,
            tokens.text_secondary,
        );
    } else {
        for (idx, app) in filtered.iter().enumerate() {
            let r = idx / cols;
            let c = idx % cols;
            let cx = fx + c as f32 * (card_w + gap);
            let cy = list_top + r as f32 * (card_h + gap) - scroll_y;
            if cy + card_h < list_top - 4.0 || cy > list_bottom + 4.0 {
                continue;
            }
            let card_r = [cx, cy, card_w, card_h];
            let vis_top = cy.max(list_top);
            let vis_bot = (cy + card_h).min(list_bottom);
            let hit_r = [cx, vis_top, card_w, (vis_bot - vis_top).max(0.0)];
            let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, hit_r));

            draw_glass_pill(
                ctx,
                card_r,
                12.0,
                if hovered {
                    [accent[0], accent[1], accent[2], 0.20]
                } else {
                    surface_fill(tokens, 0.07)
                },
                if hovered {
                    [accent[0], accent[1], accent[2], 0.62]
                } else {
                    hairline_color(tokens, 0.14)
                },
                if hovered { 1.05 } else { 0.8 },
            );

            let icon_r = [cx + 10.0, cy + (card_h - 32.0) * 0.5, 32.0, 32.0];
            if !draw_cached_bitmap_icon(
                ctx,
                icon_r,
                &app.exec_path,
                48,
                icon_rgba_cache,
                icon_bmp_cache,
            ) {
                draw_glass_pill(
                    ctx,
                    icon_r,
                    8.0,
                    [accent[0], accent[1], accent[2], 0.18],
                    [accent[0], accent[1], accent[2], 0.36],
                    0.8,
                );
                draw_app_icon_fallback(
                    ctx,
                    inset_rect(icon_r, 6.0),
                    tokens.text_primary,
                );
            }

            let tx = icon_r[0] + icon_r[2] + 10.0;
            let tw = (cx + card_w - 10.0 - tx).max(40.0);
            draw_text(
                ctx,
                dwrite,
                &app.name,
                [tx, cy + 9.0, tw, 18.0],
                12.5,
                600,
                tokens.text_primary,
                false,
                false,
            );
            let sub = if app.category.is_empty() {
                "Application"
            } else {
                app.category.as_str()
            };
            draw_text(
                ctx,
                dwrite,
                sub,
                [tx, cy + 29.0, tw, 16.0],
                10.5,
                400,
                tokens.text_secondary,
                false,
                false,
            );

            if hit_r[3] > 2.0 {
                hits.push(HitRect {
                    rect: hit_r,
                    action: ClickTarget::ModalPickPreset {
                        label: app.name.clone(),
                        action: app.exec_path.clone(),
                        tile_kind: "app".to_string(),
                    },
                });
            }
        }
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let btn_y = mr[1] + mr[3] - 46.0;
    draw_text_left_vcentered(
        ctx,
        dwrite,
        &format!("{} apps  ·  Click to add or press Enter", filtered.len()),
        [fx, btn_y, (fw - 210.0).max(80.0), 30.0],
        11.0,
        400,
        tokens.text_secondary,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 216.0, btn_y, 110.0, 30.0],
        "Browse .exe...",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalBrowseFile,
        hits,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 98.0, btn_y, 76.0, 30.0],
        "Cancel",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalCancel,
        hits,
    );

    max_scroll_y
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_pick_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    mr: [f32; 4],
    modal: &LaunchpadModal,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) -> f32 {
    let fx = mr[0] + 22.0;
    let fw = mr[2] - 44.0;
    let list_top = mr[1] + 76.0;
    let list_bottom = (mr[1] + mr[3] - 56.0).max(list_top + 60.0);
    let list_h = list_bottom - list_top;

    let cols = 2usize;
    let gap = 12.0f32;
    let card_w = (fw - gap) * 0.5;
    let card_h = 74.0f32;
    let total_rows = WIDGET_PRESETS.len().div_ceil(cols);
    let content_h = total_rows as f32 * card_h + (total_rows.saturating_sub(1)) as f32 * gap;
    let max_scroll_y = (content_h - list_h).max(0.0);
    let scroll_y = modal.scroll_y.clamp(0.0, max_scroll_y);

    unsafe {
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: fx - 2.0,
                top: list_top,
                right: fx + fw + 2.0,
                bottom: list_bottom,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    for (idx, preset) in WIDGET_PRESETS.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let cx = fx + c as f32 * (card_w + gap);
        let cy = list_top + r as f32 * (card_h + gap) - scroll_y;
        if cy + card_h < list_top - 4.0 || cy > list_bottom + 4.0 {
            continue;
        }
        let card_r = [cx, cy, card_w, card_h];
        let vis_top = cy.max(list_top);
        let vis_bot = (cy + card_h).min(list_bottom);
        let hit_r = [cx, vis_top, card_w, (vis_bot - vis_top).max(0.0)];
        let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, hit_r));

        draw_glass_pill(
            ctx,
            card_r,
            14.0,
            if hovered {
                [accent[0], accent[1], accent[2], 0.20]
            } else {
                surface_fill(tokens, 0.08)
            },
            if hovered {
                [accent[0], accent[1], accent[2], 0.62]
            } else {
                hairline_color(tokens, 0.16)
            },
            if hovered { 1.1 } else { 0.85 },
        );

        let icon_r = [cx + 12.0, cy + (card_h - 38.0) * 0.5, 38.0, 38.0];
        draw_glass_pill(
            ctx,
            icon_r,
            10.0,
            [accent[0], accent[1], accent[2], 0.20],
            [accent[0], accent[1], accent[2], 0.42],
            0.8,
        );
        let ir = inset_rect(icon_r, 8.0);
        match preset.action {
            "widget:clock_calendar" | "widget:alarm_stopwatch" => {
                draw_timer_icon(ctx, d2d_factory, ir, tokens.text_primary)
            }
            "widget:media_player" => draw_music_icon(ctx, d2d_factory, ir, tokens.text_primary),
            "widget:system_monitor" | "widget:battery" => {
                draw_telemetry_icon(ctx, ir, tokens.text_primary)
            }
            _ => draw_widget_icon(ctx, ir, tokens.text_primary),
        }

        let tx = icon_r[0] + icon_r[2] + 12.0;
        let tw = (cx + card_w - 12.0 - tx).max(40.0);
        draw_text(
            ctx,
            dwrite,
            preset.label,
            [tx, cy + 12.0, tw, 20.0],
            13.0,
            600,
            tokens.text_primary,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            preset.description,
            [tx, cy + 33.0, tw, 32.0],
            11.0,
            400,
            tokens.text_secondary,
            true,
            false,
        );

        if hit_r[3] > 2.0 {
            hits.push(HitRect {
                rect: hit_r,
                action: ClickTarget::ModalPickPreset {
                    label: preset.label.to_string(),
                    action: preset.action.to_string(),
                    tile_kind: "widget".to_string(),
                },
            });
        }
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let btn_y = mr[1] + mr[3] - 46.0;
    draw_text_left_vcentered(
        ctx,
        dwrite,
        "Click any widget card to add it",
        [fx, btn_y, fw - 96.0, 30.0],
        11.5,
        400,
        tokens.text_secondary,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 104.0, btn_y, 82.0, 30.0],
        "Cancel",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalCancel,
        hits,
    );

    max_scroll_y
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_pick_action(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    mr: [f32; 4],
    modal: &LaunchpadModal,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) -> f32 {
    let fx = mr[0] + 22.0;
    let fw = mr[2] - 44.0;
    let list_top = mr[1] + 76.0;
    let list_bottom = (mr[1] + mr[3] - 56.0).max(list_top + 60.0);
    let list_h = list_bottom - list_top;

    let cols = 2usize;
    let gap = 10.0f32;
    let card_w = (fw - gap) * 0.5;
    let card_h = 62.0f32;
    let total_rows = SYSTEM_ACTION_PRESETS.len().div_ceil(cols);
    let content_h = total_rows as f32 * card_h + (total_rows.saturating_sub(1)) as f32 * gap;
    let max_scroll_y = (content_h - list_h).max(0.0);
    let scroll_y = modal.scroll_y.clamp(0.0, max_scroll_y);

    unsafe {
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: fx - 2.0,
                top: list_top,
                right: fx + fw + 2.0,
                bottom: list_bottom,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    for (idx, preset) in SYSTEM_ACTION_PRESETS.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let cx = fx + c as f32 * (card_w + gap);
        let cy = list_top + r as f32 * (card_h + gap) - scroll_y;
        if cy + card_h < list_top - 4.0 || cy > list_bottom + 4.0 {
            continue;
        }
        let card_r = [cx, cy, card_w, card_h];
        let vis_top = cy.max(list_top);
        let vis_bot = (cy + card_h).min(list_bottom);
        let hit_r = [cx, vis_top, card_w, (vis_bot - vis_top).max(0.0)];
        let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, hit_r));

        draw_glass_pill(
            ctx,
            card_r,
            13.0,
            if hovered {
                [accent[0], accent[1], accent[2], 0.20]
            } else {
                surface_fill(tokens, 0.08)
            },
            if hovered {
                [accent[0], accent[1], accent[2], 0.62]
            } else {
                hairline_color(tokens, 0.16)
            },
            if hovered { 1.1 } else { 0.85 },
        );

        let icon_r = [cx + 12.0, cy + (card_h - 34.0) * 0.5, 34.0, 34.0];
        draw_glass_pill(
            ctx,
            icon_r,
            9.0,
            [accent[0], accent[1], accent[2], 0.18],
            [accent[0], accent[1], accent[2], 0.38],
            0.8,
        );
        draw_action_preset_icon(
            ctx,
            d2d_factory,
            preset.action,
            inset_rect(icon_r, 8.0),
            tokens.text_primary,
        );

        let tx = icon_r[0] + icon_r[2] + 10.0;
        let tw = (cx + card_w - 10.0 - tx).max(40.0);
        draw_text(
            ctx,
            dwrite,
            preset.label,
            [tx, cy + 10.0, tw, 18.0],
            12.5,
            600,
            tokens.text_primary,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            preset.description,
            [tx, cy + 29.0, tw, 28.0],
            10.5,
            400,
            tokens.text_secondary,
            true,
            false,
        );

        if hit_r[3] > 2.0 {
            hits.push(HitRect {
                rect: hit_r,
                action: ClickTarget::ModalPickPreset {
                    label: preset.label.to_string(),
                    action: preset.action.to_string(),
                    tile_kind: preset.tile_kind.to_string(),
                },
            });
        }
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let btn_y = mr[1] + mr[3] - 46.0;
    draw_text_left_vcentered(
        ctx,
        dwrite,
        "Scroll to see all actions  ·  Click any card to add",
        [fx, btn_y, fw - 96.0, 30.0],
        11.5,
        400,
        tokens.text_secondary,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 104.0, btn_y, 82.0, 30.0],
        "Cancel",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalCancel,
        hits,
    );

    max_scroll_y
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_pick_shortcut(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    mr: [f32; 4],
    replacing: bool,
    modal: &LaunchpadModal,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let fx = mr[0] + 22.0;
    let fw = mr[2] - 44.0;
    let mut y = mr[1] + 78.0;

    draw_text(
        ctx,
        dwrite,
        "Quick Presets (1-click add)",
        [fx, y, fw, 16.0],
        11.5,
        600,
        tokens.text_secondary,
        false,
        false,
    );
    y += 22.0;

    let presets = quick_shortcut_presets();
    let cols = 3usize;
    let gap = 8.0f32;
    let chip_w = (fw - gap * (cols as f32 - 1.0)) / cols as f32;
    let chip_h = 32.0f32;
    for (idx, (label, action, tile_kind)) in presets.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let chip_r = [
            fx + c as f32 * (chip_w + gap),
            y + r as f32 * (chip_h + gap),
            chip_w,
            chip_h,
        ];
        draw_modal_button(
            ctx,
            dwrite,
            chip_r,
            label,
            false,
            false,
            tokens,
            accent,
            hover_dip,
            ClickTarget::ModalPickPreset {
                label: label.clone(),
                action: action.clone(),
                tile_kind: tile_kind.clone(),
            },
            hits,
        );
    }

    let rows = presets.len().div_ceil(cols);
    y += rows as f32 * chip_h + rows.saturating_sub(1) as f32 * gap + 18.0;

    draw_hairline_h(ctx, fx, y, fw, hairline_color(tokens, 0.14));
    y += 12.0;

    draw_text(
        ctx,
        dwrite,
        "Or create a custom folder, file, or website URL",
        [fx, y, fw, 16.0],
        11.5,
        600,
        tokens.text_secondary,
        false,
        false,
    );
    y += 22.0;

    draw_text(
        ctx,
        dwrite,
        "Display Name (optional - auto-detected if empty)",
        [fx, y, fw, 15.0],
        11.0,
        500,
        tokens.text_secondary,
        false,
        false,
    );
    draw_modal_text_input(
        ctx,
        dwrite,
        [fx, y + 18.0, fw, 32.0],
        &modal.label,
        "e.g. Projects, YouTube, Steam...",
        modal.active_field == 0,
        caret_on,
        tokens,
        accent,
        0,
        hits,
    );
    y += 58.0;

    draw_text(
        ctx,
        dwrite,
        "Target Path or URL (Ctrl+V to paste)",
        [fx, y, fw, 15.0],
        11.0,
        500,
        tokens.text_secondary,
        false,
        false,
    );
    let browse_pair_w = 176.0;
    let input_w = (fw - browse_pair_w - 8.0).max(160.0);
    draw_modal_text_input(
        ctx,
        dwrite,
        [fx, y + 18.0, input_w, 32.0],
        &modal.action,
        "https://...  or  C:\\Users\\...",
        modal.active_field == 1,
        caret_on,
        tokens,
        accent,
        1,
        hits,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [fx + input_w + 8.0, y + 18.0, 82.0, 32.0],
        "File...",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalBrowseFile,
        hits,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [fx + input_w + 96.0, y + 18.0, 82.0, 32.0],
        "Folder...",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalBrowseFolder,
        hits,
    );

    let btn_y = mr[1] + mr[3] - 46.0;
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 210.0, btn_y, 82.0, 30.0],
        "Cancel",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalCancel,
        hits,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 120.0, btn_y, 98.0, 30.0],
        if replacing {
            "Replace Tile"
        } else {
            "Add Tile"
        },
        true,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalSave,
        hits,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_modal_edit_tile(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    mr: [f32; 4],
    modal: &LaunchpadModal,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let wkind = TileWizardKind::from_tile_kind(&modal.tile_kind, &modal.action);
    draw_text(
        ctx,
        dwrite,
        "Edit Tile",
        [mr[0] + 22.0, mr[1] + 20.0, 120.0, 24.0],
        16.0,
        600,
        tokens.text_primary,
        false,
        false,
    );

    let badge_r = [mr[0] + 104.0, mr[1] + 21.0, 62.0, 22.0];
    draw_glass_pill(
        ctx,
        badge_r,
        11.0,
        [accent[0], accent[1], accent[2], 0.18],
        [accent[0], accent[1], accent[2], 0.44],
        0.8,
    );
    draw_text_centered(
        ctx,
        dwrite,
        wkind.badge_tag(),
        badge_r,
        10.0,
        600,
        tokens.text_primary,
    );

    let change_r = [mr[0] + mr[2] - 166.0, mr[1] + 18.0, 112.0, 28.0];
    draw_modal_button(
        ctx,
        dwrite,
        change_r,
        "Change Type...",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalSwitchToWizard,
        hits,
    );

    let fx = mr[0] + 22.0;
    let fw = mr[2] - 44.0;
    let mut fy = mr[1] + 64.0;

    draw_text(
        ctx,
        dwrite,
        "Display Name",
        [fx, fy, fw, 15.0],
        11.0,
        500,
        tokens.text_secondary,
        false,
        false,
    );
    draw_modal_text_input(
        ctx,
        dwrite,
        [fx, fy + 18.0, fw, 32.0],
        &modal.label,
        "Tile name",
        modal.active_field == 0,
        caret_on,
        tokens,
        accent,
        0,
        hits,
    );
    fy += 60.0;

    draw_text(
        ctx,
        dwrite,
        "Target (App, Folder, URL or Command)",
        [fx, fy, fw, 15.0],
        11.0,
        500,
        tokens.text_secondary,
        false,
        false,
    );
    let can_browse = !matches!(wkind, TileWizardKind::Widget | TileWizardKind::Action);
    let target_w = if can_browse { (fw - 92.0).max(160.0) } else { fw };
    draw_modal_text_input(
        ctx,
        dwrite,
        [fx, fy + 18.0, target_w, 32.0],
        &modal.action,
        "Path, URL or action",
        modal.active_field == 1,
        caret_on,
        tokens,
        accent,
        1,
        hits,
    );
    if can_browse {
        draw_modal_button(
            ctx,
            dwrite,
            [fx + target_w + 8.0, fy + 18.0, 84.0, 32.0],
            "Browse...",
            false,
            false,
            tokens,
            accent,
            hover_dip,
            ClickTarget::ModalBrowseFile,
            hits,
        );
    }
    fy += 64.0;

    draw_text(
        ctx,
        dwrite,
        "Tile Accent Color",
        [fx, fy, fw, 15.0],
        11.0,
        500,
        tokens.text_secondary,
        false,
        false,
    );
    fy += 20.0;

    let swatch_w = 54.0f32;
    let swatch_h = 28.0f32;
    let swatch_gap = 8.0f32;
    for (idx, (name, hex)) in ACCENT_SWATCHES.iter().enumerate() {
        let sx = fx + idx as f32 * (swatch_w + swatch_gap);
        if sx + swatch_w > fx + fw + 2.0 {
            break;
        }
        let sr = [sx, fy, swatch_w, swatch_h];
        let selected = modal.accent_hex.eq_ignore_ascii_case(hex);
        let swatch_col = parse_accent_hex(hex).unwrap_or(accent);
        draw_glass_pill(
            ctx,
            sr,
            9.0,
            if hex.is_empty() {
                surface_fill(tokens, if selected { 0.22 } else { 0.10 })
            } else {
                [
                    swatch_col[0],
                    swatch_col[1],
                    swatch_col[2],
                    if selected { 0.48 } else { 0.24 },
                ]
            },
            if selected {
                [1.0, 1.0, 1.0, 0.86]
            } else {
                [swatch_col[0], swatch_col[1], swatch_col[2], 0.45]
            },
            if selected { 1.4 } else { 0.8 },
        );
        draw_text_centered(
            ctx,
            dwrite,
            name,
            sr,
            10.5,
            if selected { 600 } else { 500 },
            tokens.text_primary,
        );
        hits.push(HitRect {
            rect: sr,
            action: ClickTarget::ModalSetAccent((*hex).to_string()),
        });
    }

    let _ = d2d_factory;
    let btn_y = mr[1] + mr[3] - 48.0;
    draw_modal_button(
        ctx,
        dwrite,
        [fx, btn_y, 108.0, 30.0],
        "Remove Tile",
        false,
        true,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalDeleteTile,
        hits,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 196.0, btn_y, 84.0, 30.0],
        "Cancel",
        false,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalCancel,
        hits,
    );
    draw_modal_button(
        ctx,
        dwrite,
        [mr[0] + mr[2] - 104.0, btn_y, 82.0, 30.0],
        "Save",
        true,
        false,
        tokens,
        accent,
        hover_dip,
        ClickTarget::ModalSave,
        hits,
    );
}
