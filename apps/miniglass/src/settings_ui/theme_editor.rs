use miniglass_core::i18n::tr;
use miniglass_core::{profile_slug, ThemeId, ThemeTokens};
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use super::state::{pt_in, HitBtn, HitZone, TabDrawCtx};
use super::widgets_helpers::{draw_compact_btn, draw_section_label, push_clipped_hit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeEditorSlider {
    TintR,
    TintG,
    TintB,
    TintA,
    SpecularA,
    TextLuma,
    CornerRadius,
    Refraction,
}

#[derive(Debug, Clone)]
pub(super) struct ThemeEditorState {
    pub(super) draft: ThemeTokens,
    pub(super) name_buf: String,
    pub(super) editing_name: bool,
}

impl Default for ThemeEditorState {
    fn default() -> Self {
        let mut draft = ThemeTokens::from_preset(ThemeId::LiquidGlass);
        draft.id = "custom_liquid".into();
        draft.name = "My Liquid Theme".into();
        Self {
            draft,
            name_buf: "My Liquid Theme".into(),
            editing_name: false,
        }
    }
}

impl ThemeEditorState {
    pub(super) fn sync_from_tokens(&mut self, tokens: &ThemeTokens) {
        self.draft = tokens.clone();
        let next_name = if tokens.name.trim().is_empty() {
            "Custom Theme".to_string()
        } else if tokens.name.ends_with(" Custom") {
            tokens.name.clone()
        } else {
            format!("{} Custom", tokens.name)
        };
        self.name_buf = next_name.clone();
        self.draft.name = next_name;
        self.draft.id = profile_slug(&self.draft.name);
        self.editing_name = false;
    }

    pub(super) fn slider_value(&self, field: ThemeEditorSlider) -> f32 {
        match field {
            ThemeEditorSlider::TintR => self.draft.tint[0].clamp(0.0, 1.0),
            ThemeEditorSlider::TintG => self.draft.tint[1].clamp(0.0, 1.0),
            ThemeEditorSlider::TintB => self.draft.tint[2].clamp(0.0, 1.0),
            ThemeEditorSlider::TintA => self.draft.tint[3].clamp(0.0, 1.0),
            ThemeEditorSlider::SpecularA => self.draft.specular[3].clamp(0.0, 1.0),
            ThemeEditorSlider::TextLuma => {
                ((self.draft.text_primary[0]
                    + self.draft.text_primary[1]
                    + self.draft.text_primary[2])
                    / 3.0)
                    .clamp(0.0, 1.0)
            }
            ThemeEditorSlider::CornerRadius => {
                ((self.draft.corner_radius - 4.0) / 28.0).clamp(0.0, 1.0)
            }
            ThemeEditorSlider::Refraction => {
                (self.draft.refraction_strength / 2.0).clamp(0.0, 1.0)
            }
        }
    }

    pub(super) fn set_slider_normalized(&mut self, field: ThemeEditorSlider, t: f32) -> bool {
        let t = t.clamp(0.0, 1.0);
        let prev = self.slider_value(field);
        if (prev - t).abs() <= 0.002 {
            return false;
        }
        match field {
            ThemeEditorSlider::TintR => {
                self.draft.tint[0] = t;
                self.draft.card_tint[0] = t;
            }
            ThemeEditorSlider::TintG => {
                self.draft.tint[1] = t;
                self.draft.card_tint[1] = t;
            }
            ThemeEditorSlider::TintB => {
                self.draft.tint[2] = t;
                self.draft.card_tint[2] = t;
            }
            ThemeEditorSlider::TintA => {
                self.draft.tint[3] = t;
                self.draft.card_tint[3] = (t * 0.92).clamp(0.0, 1.0);
            }
            ThemeEditorSlider::SpecularA => {
                self.draft.specular[3] = t;
            }
            ThemeEditorSlider::TextLuma => {
                self.draft.text_primary = [t, t, t, 0.96];
                self.draft.text_secondary = [t, t, t, 0.68];
            }
            ThemeEditorSlider::CornerRadius => {
                self.draft.corner_radius = (4.0 + t * 28.0).round();
            }
            ThemeEditorSlider::Refraction => {
                self.draft.refraction_strength = ((t * 2.0) * 100.0).round() / 100.0;
            }
        }
        true
    }

    pub(super) fn toggle_dark(&mut self) {
        self.draft.dark = !self.draft.dark;
        if self.draft.dark {
            self.draft.text_primary = [0.95, 0.97, 1.0, 0.96];
            self.draft.text_secondary = [0.76, 0.82, 0.90, 0.72];
        } else {
            self.draft.text_primary = [0.09, 0.11, 0.16, 0.96];
            self.draft.text_secondary = [0.24, 0.28, 0.36, 0.76];
        }
    }

    pub(super) fn to_saveable_tokens(&self) -> ThemeTokens {
        let mut out = self.draft.clone();
        let trimmed = self.name_buf.trim();
        let display_name = if trimmed.is_empty() {
            "Custom Theme".to_string()
        } else {
            trimmed.to_string()
        };
        let mut slug = profile_slug(&display_name);
        if slug.is_empty() {
            slug = "custom_theme".into();
        }
        out.id = slug;
        out.name = display_name;
        out.oled_pure = out.dark
            && out.tint[0] < 0.03
            && out.tint[1] < 0.03
            && out.tint[2] < 0.03;
        out
    }
}

pub(super) fn draw_section(c: &mut TabDrawCtx<'_>, editor: &ThemeEditorState) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let tokens = c.tokens;
    let accent = c.accent;
    let cursor_dip = c.view.cursor_dip;
    let vp = c.vp;
    let cx = c.cx;
    let cw = c.cw;
    let pri = c.pri;
    let sec = c.sec;
    let soft_group = c.soft_group;
    let card_border = c.card_border;
    let row_divider = c.row_divider;
    let hits = &mut *c.hits;
    let lang = c.cfg.language;
    let mut cy = c.cy;

    draw_section_label(ctx, dwrite, tr(lang, "theme_editor.title"), cx, cy, cw * 0.55, sec);
    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 124.0, cy - 4.0, 124.0, 24.0],
        tr(lang, "theme_editor.load_active"),
        HitBtn::ThemeEditorLoadActive,
        tokens,
        accent,
        false,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += 24.0;

    // Live Preview Card
    let preview_h = 104.0;
    let preview_outer = [cx, cy, cw, preview_h];
    draw_glass_pill(ctx, preview_outer, 14.0, soft_group, card_border, 0.75);
    draw_text(
        ctx,
        dwrite,
        tr(lang, "theme_editor.preview"),
        [cx + 16.0, cy + 8.0, 140.0, 16.0],
        10.8,
        600,
        sec,
        false,
        false,
    );

    let draft = &editor.draft;
    let inner_r = [cx + 16.0, cy + 28.0, cw - 32.0, 64.0];
    let preview_fill = [
        draft.tint[0],
        draft.tint[1],
        draft.tint[2],
        draft.tint[3].clamp(0.18, 0.98),
    ];
    let preview_border = [
        draft.specular[0],
        draft.specular[1],
        draft.specular[2],
        draft.specular[3].clamp(0.10, 1.0),
    ];
    draw_glass_pill(
        ctx,
        inner_r,
        draft.corner_radius.clamp(4.0, 28.0),
        preview_fill,
        preview_border,
        1.4,
    );
    let preview_title = if editor.name_buf.trim().is_empty() {
        tr(lang, "theme_editor.default_name")
    } else {
        editor.name_buf.trim()
    };
    draw_text(
        ctx,
        dwrite,
        preview_title,
        [inner_r[0] + 16.0, inner_r[1] + 11.0, inner_r[2] - 130.0, 20.0],
        14.0,
        700,
        draft.text_primary,
        false,
        true,
    );
    let preview_meta = format!(
        "RGBA ({:.0}, {:.0}, {:.0}, {:.0}%) | Radius {:.0}px | Refr {:.2}",
        draft.tint[0] * 255.0,
        draft.tint[1] * 255.0,
        draft.tint[2] * 255.0,
        draft.tint[3] * 100.0,
        draft.corner_radius,
        draft.refraction_strength
    );
    draw_text(
        ctx,
        dwrite,
        &preview_meta,
        [inner_r[0] + 16.0, inner_r[1] + 35.0, inner_r[2] - 130.0, 16.0],
        10.6,
        500,
        draft.text_secondary,
        false,
        true,
    );
    let sample_pill = [inner_r[0] + inner_r[2] - 102.0, inner_r[1] + 18.0, 86.0, 28.0];
    draw_glass_pill(
        ctx,
        sample_pill,
        (draft.corner_radius * 0.5).clamp(4.0, 14.0),
        [accent[0], accent[1], accent[2], 0.32],
        preview_border,
        1.0,
    );
    draw_text_centered(
        ctx,
        dwrite,
        if draft.dark {
            tr(lang, "theme_editor.dark")
        } else {
            tr(lang, "theme_editor.light")
        },
        sample_pill,
        11.2,
        600,
        draft.text_primary,
    );
    cy += preview_h + 10.0;

    // Name input + Dark/Light toggle + Save JSON card
    let top_row_h = 44.0;
    let slider_h = 44.0;
    let sliders: [(String, String, ThemeEditorSlider); 8] = [
        (
            format!("{} (R)", tr(lang, "theme_editor.tint")),
            format!("{:.0}", draft.tint[0] * 255.0),
            ThemeEditorSlider::TintR,
        ),
        (
            format!("{} (G)", tr(lang, "theme_editor.tint")),
            format!("{:.0}", draft.tint[1] * 255.0),
            ThemeEditorSlider::TintG,
        ),
        (
            format!("{} (B)", tr(lang, "theme_editor.tint")),
            format!("{:.0}", draft.tint[2] * 255.0),
            ThemeEditorSlider::TintB,
        ),
        (
            format!("{} (Alpha)", tr(lang, "theme_editor.tint")),
            format!("{:.0}%", draft.tint[3] * 100.0),
            ThemeEditorSlider::TintA,
        ),
        (
            tr(lang, "theme_editor.specular").to_string(),
            format!("{:.0}%", draft.specular[3] * 100.0),
            ThemeEditorSlider::SpecularA,
        ),
        (
            tr(lang, "theme_editor.text").to_string(),
            format!("{:.0}%", editor.slider_value(ThemeEditorSlider::TextLuma) * 100.0),
            ThemeEditorSlider::TextLuma,
        ),
        (
            tr(lang, "theme_editor.corner_radius").to_string(),
            format!("{:.0} px", draft.corner_radius),
            ThemeEditorSlider::CornerRadius,
        ),
        (
            tr(lang, "theme_editor.refraction").to_string(),
            format!("{:.2}", draft.refraction_strength),
            ThemeEditorSlider::Refraction,
        ),
    ];

    let card_h = top_row_h + sliders.len() as f32 * slider_h;
    draw_glass_pill(ctx, [cx, cy, cw, card_h], 14.0, soft_group, card_border, 0.75);

    // Name box + Dark/Light + Save buttons
    let name_box = [cx + 14.0, cy + 8.0, (cw - 244.0).max(120.0), 28.0];
    let name_border = if editor.editing_name {
        [accent[0], accent[1], accent[2], 0.72]
    } else {
        card_border
    };
    draw_glass_pill(
        ctx,
        name_box,
        8.0,
        surface_fill(tokens, if editor.editing_name { 0.14 } else { 0.06 }),
        name_border,
        if editor.editing_name { 1.15 } else { 0.7 },
    );
    let display_name = if editor.editing_name {
        format!("{}|", editor.name_buf)
    } else if !editor.name_buf.is_empty() {
        editor.name_buf.clone()
    } else {
        tr(lang, "theme_editor.name").to_string()
    };
    draw_text(
        ctx,
        dwrite,
        &display_name,
        [name_box[0] + 10.0, name_box[1] + 6.0, name_box[2] - 20.0, 16.0],
        11.6,
        500,
        if editor.editing_name || !editor.name_buf.is_empty() {
            pri
        } else {
            sec
        },
        false,
        true,
    );
    push_clipped_hit(
        hits,
        name_box,
        HitBtn::ThemeEditorStartEditName,
        vp.top,
        vp.bottom,
    );

    draw_compact_btn(
        ctx,
        dwrite,
        hits,
        [cx + cw - 220.0, cy + 8.0, 74.0, 28.0],
        if draft.dark {
            tr(lang, "theme_editor.dark")
        } else {
            tr(lang, "theme_editor.light")
        },
        HitBtn::ThemeEditorToggleDark,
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
        [cx + cw - 140.0, cy + 8.0, 126.0, 28.0],
        tr(lang, "common.save"),
        HitBtn::ThemeEditorSaveJson,
        tokens,
        accent,
        true,
        false,
        cursor_dip,
        vp.top,
        vp.bottom,
    );
    cy += top_row_h;

    for (label, val_txt, field) in &sliders {
        draw_hairline_h(ctx, cx + 16.0, cy, cw - 32.0, row_divider);
        draw_editor_slider_row(
            ctx,
            dwrite,
            hits,
            [cx, cy, cw, slider_h],
            label,
            val_txt,
            editor.slider_value(*field),
            *field,
            tokens,
            accent,
            cursor_dip,
            vp.top,
            vp.bottom,
        );
        cy += slider_h;
    }

    c.cy = cy + 16.0;
}

#[allow(clippy::too_many_arguments)]
fn draw_editor_slider_row(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    dwrite: &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
    hits: &mut Vec<HitZone>,
    row_rect: [f32; 4],
    label: &str,
    val_txt: &str,
    norm_val: f32,
    field: ThemeEditorSlider,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    cursor_dip: Option<[f32; 2]>,
    vp_top: f32,
    vp_bottom: f32,
) {
    let [rx, ry, rw, _rh] = row_rect;
    let t = norm_val.clamp(0.0, 1.0);
    draw_text(
        ctx,
        dwrite,
        label,
        [rx + 16.0, ry + 6.0, rw - 92.0, 16.0],
        11.8,
        600,
        tokens.text_primary,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        val_txt,
        [rx + rw - 76.0, ry + 6.0, 60.0, 16.0],
        11.4,
        600,
        accent,
        true,
        false,
    );

    let track_x = rx + 16.0;
    let track_w = (rw - 32.0).max(40.0);
    let track_y = ry + 28.0;
    let track_h = 6.0;

    draw_glass_pill(
        ctx,
        [track_x, track_y, track_w, track_h],
        3.0,
        surface_fill(tokens, 0.14),
        hairline_color(tokens, 0.12),
        0.5,
    );
    draw_glass_pill(
        ctx,
        [track_x, track_y, (track_w * t).max(track_h), track_h],
        3.0,
        accent,
        [0.0; 4],
        0.0,
    );

    let hit_r = [track_x - 4.0, track_y - 9.0, track_w + 8.0, 24.0];
    let hov = pt_in(cursor_dip, hit_r);
    let knob = if hov { 14.0 } else { 12.0 };
    let kx = (track_x + track_w * t - knob * 0.5).clamp(track_x, track_x + track_w - knob);
    let ky = track_y + (track_h - knob) * 0.5;
    draw_glass_pill(
        ctx,
        [kx, ky, knob, knob],
        knob * 0.5,
        [0.98, 0.99, 1.0, 0.98],
        hairline_color(tokens, 0.30),
        0.85,
    );

    push_clipped_hit(
        hits,
        hit_r,
        HitBtn::ThemeEditorSlider {
            field,
            track_x,
            track_w,
        },
        vp_top,
        vp_bottom,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_editor_sliders_update_draft_and_produce_valid_slug() {
        let mut ed = ThemeEditorState {
            name_buf: "Ocean Sunset!".into(),
            ..Default::default()
        };
        assert!(ed.set_slider_normalized(ThemeEditorSlider::TintR, 0.25));
        assert!(ed.set_slider_normalized(ThemeEditorSlider::TintA, 0.80));
        assert!(ed.set_slider_normalized(ThemeEditorSlider::CornerRadius, 0.50));
        assert!(ed.set_slider_normalized(ThemeEditorSlider::Refraction, 0.75));

        let saved = ed.to_saveable_tokens();
        assert_eq!(saved.id, "ocean-sunset");
        assert_eq!(saved.name, "Ocean Sunset!");
        assert!((saved.tint[0] - 0.25).abs() < 1e-4);
        assert!((saved.tint[3] - 0.80).abs() < 1e-4);
        assert!((saved.corner_radius - 18.0).abs() < 0.5);
        assert!((saved.refraction_strength - 1.50).abs() < 0.02);
    }
}
