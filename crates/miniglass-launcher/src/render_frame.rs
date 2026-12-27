use std::collections::HashMap;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::Language;
use miniglass_core::{HardwareSnapshot, MediaSnapshot, PowerAction, ThemeTokens};

use crate::apps_index::{AppIconCache, IndexedApp};
use crate::launchpad::{DragTileState, LaunchpadLayoutPlan, LaunchpadModal};
use crate::modals::draw_launchpad_modal;
use crate::render_launchpad::{
    draw_launcher_power_button, draw_launcher_power_popover, draw_launchpad_sections,
};
use crate::render_spotlight::{draw_spotlight_results, draw_spotlight_search_bar};
use crate::search::SearchResult;
use crate::{ClickTarget, HitRect, LauncherLayout};

/// Bundled rendering inputs and mutable caches/hit-test buffers for one launcher frame.
pub(crate) struct LauncherDrawContext<'a> {
    pub ctx: &'a ID2D1DeviceContext,
    pub dwrite: &'a IDWriteFactory,
    pub d2d_factory: &'a ID2D1Factory1,
    pub dip_w: f32,
    pub dip_h: f32,
    pub alpha: f32,
    pub panel_scale: f32,
    pub panel_slide_y: f32,
    pub res_t: f32,
    pub anim_drop_h: f32,
    pub tokens: &'a ThemeTokens,
    pub accent: [f32; 4],
    pub hw: &'a HardwareSnapshot,
    pub media: &'a MediaSnapshot,
    pub query: &'a str,
    pub search_focused: bool,
    pub caret_on: bool,
    pub results: &'a [SearchResult],
    pub selected_idx: usize,
    pub layout: &'a LauncherLayout,
    pub plan: &'a LaunchpadLayoutPlan,
    pub edit_mode: bool,
    pub drag_state: Option<&'a DragTileState>,
    pub active_section_drag_id: Option<&'a str>,
    pub apps: &'a [IndexedApp],
    pub modal: Option<&'a LaunchpadModal>,
    pub power_menu_open: bool,
    pub pending_power_confirm: Option<PowerAction>,
    pub lang: Language,
    pub hover_dip: Option<[f32; 2]>,
    pub icon_rgba_cache: &'a mut AppIconCache,
    pub icon_bmp_cache: &'a mut HashMap<String, Option<ID2D1Bitmap1>>,
    pub hits: &'a mut Vec<HitRect>,
}

pub(crate) fn draw_launcher_d2d(d: &mut LauncherDrawContext<'_>) -> f32 {
    if d.alpha <= 0.005 {
        return 0.0;
    }

    d.hits.push(HitRect {
        rect: [0.0, 0.0, d.dip_w, d.dip_h],
        action: ClickTarget::BackgroundDismiss,
    });

    let use_anim_layer =
        d.alpha < 0.998 || (d.panel_scale - 1.0).abs() > 0.0005 || d.panel_slide_y.abs() > 0.05;
    unsafe {
        if use_anim_layer {
            let cx = d.dip_w * 0.5;
            let cy = d.dip_h * 0.36;
            let xform = Matrix3x2 {
                M11: d.panel_scale,
                M12: 0.0,
                M21: 0.0,
                M22: d.panel_scale,
                M31: cx * (1.0 - d.panel_scale),
                M32: cy * (1.0 - d.panel_scale) + d.panel_slide_y,
            };
            d.ctx.SetTransform(&xform);
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: d.dip_w,
                    bottom: d.dip_h,
                },
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: d.alpha.clamp(0.0, 1.0),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                ..Default::default()
            };
            d.ctx.PushLayer(&params, None);
        }
    }

    draw_spotlight_search_bar(
        d.ctx,
        d.dwrite,
        d.d2d_factory,
        d.layout.search_rect,
        d.tokens,
        d.accent,
        d.query,
        d.search_focused && d.modal.is_none(),
        d.caret_on && d.modal.is_none(),
        d.results.len(),
        d.lang,
        d.hover_dip,
        d.hits,
    );

    draw_launcher_power_button(
        d.ctx,
        d.d2d_factory,
        d.layout.power_btn_rect,
        d.tokens,
        d.accent,
        d.power_menu_open,
        d.hover_dip,
        d.hits,
    );

    if !d.results.is_empty() && d.res_t > 0.01 {
        let anim_layout = LauncherLayout {
            drop_rect: [
                d.layout.drop_rect[0],
                d.layout.drop_rect[1],
                d.layout.drop_rect[2],
                d.anim_drop_h.max(d.layout.drop_rect[3].min(60.0)),
            ],
            ..*d.layout
        };
        let fade_res = d.res_t < 0.995;
        unsafe {
            if fade_res {
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: anim_layout.drop_rect[0] - 8.0,
                        top: anim_layout.drop_rect[1] - 8.0,
                        right: anim_layout.drop_rect[0] + anim_layout.drop_rect[2] + 8.0,
                        bottom: anim_layout.drop_rect[1] + anim_layout.drop_rect[3] + 8.0,
                    },
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: d.res_t,
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    ..Default::default()
                };
                d.ctx.PushLayer(&params, None);
            }
        }
        draw_spotlight_results(
            d.ctx,
            d.dwrite,
            d.d2d_factory,
            &anim_layout,
            d.tokens,
            d.accent,
            d.results,
            d.selected_idx,
            d.lang,
            d.hover_dip,
            d.icon_rgba_cache,
            d.icon_bmp_cache,
            d.hits,
        );
        unsafe {
            if fade_res {
                d.ctx.PopLayer();
            }
        }
    }

    let lp_t = 1.0 - d.res_t;
    if d.results.is_empty() && lp_t > 0.01 {
        let fade_lp = lp_t < 0.995;
        unsafe {
            if fade_lp {
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: d.dip_w,
                        bottom: d.dip_h,
                    },
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: lp_t,
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    ..Default::default()
                };
                d.ctx.PushLayer(&params, None);
            }
        }

        draw_launchpad_sections(
            d.ctx,
            d.dwrite,
            d.d2d_factory,
            d.dip_w,
            d.dip_h,
            d.plan,
            d.tokens,
            d.accent,
            d.hw,
            d.media,
            d.edit_mode,
            d.drag_state,
            d.active_section_drag_id,
            d.lang,
            d.hover_dip,
            d.icon_rgba_cache,
            d.icon_bmp_cache,
            d.hits,
        );

        unsafe {
            if fade_lp {
                d.ctx.PopLayer();
            }
        }
    }

    let mut modal_max_scroll_y = 0.0f32;
    if let Some(m) = d.modal {
        d.hits.push(HitRect {
            rect: [0.0, 0.0, d.dip_w, d.dip_h],
            action: ClickTarget::BackgroundDismiss,
        });
        modal_max_scroll_y = draw_launchpad_modal(
            d.ctx,
            d.dwrite,
            d.d2d_factory,
            d.dip_w,
            d.dip_h,
            m,
            d.caret_on,
            d.tokens,
            d.accent,
            d.lang,
            d.hover_dip,
            d.apps,
            d.icon_rgba_cache,
            d.icon_bmp_cache,
            d.hits,
        );
    }

    if d.power_menu_open {
        let pm_rect = crate::power_popover_rect(d.dip_w, d.dip_h, d.layout.power_btn_rect);
        draw_launcher_power_popover(
            d.ctx,
            d.dwrite,
            d.d2d_factory,
            pm_rect,
            d.tokens,
            d.accent,
            d.pending_power_confirm,
            d.lang,
            d.hover_dip,
            d.hits,
        );
    }

    unsafe {
        if use_anim_layer {
            d.ctx.PopLayer();
            d.ctx.SetTransform(&Matrix3x2::identity());
        }
    }

    modal_max_scroll_y
}
