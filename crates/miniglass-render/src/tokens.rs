use miniglass_core::ThemeTokens;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

use crate::d2d_helpers::draw_glass_pill;

/// Cohesive Liquid Glass typography, spacing, and surface tokens shared across
/// Dock, Widgets, Launcher, and Settings.
pub struct UiTokens;

impl UiTokens {
    pub const SHADOW_PAD: f32 = 10.0;
    pub const PANEL_PAD: f32 = 16.0;
    pub const GAP_SM: f32 = 8.0;
    pub const GAP_MD: f32 = 12.0;
    pub const GAP_LG: f32 = 18.0;

    pub const RADIUS_PANEL: f32 = 20.0;
    pub const RADIUS_CARD: f32 = 14.0;
    pub const RADIUS_CONTROL: f32 = 10.0;

    pub const FONT_HERO: f32 = 34.0;
    pub const FONT_TITLE: f32 = 17.5;
    pub const FONT_HEADING: f32 = 14.0;
    pub const FONT_BODY: f32 = 12.5;
    pub const FONT_CAPTION: f32 = 11.0;
    pub const FONT_MICRO: f32 = 9.5;
}

/// Theme-aware subtle translucent surface fill (white tint on dark themes, dark tint on light).
pub fn surface_fill(tokens: &ThemeTokens, alpha: f32) -> [f32; 4] {
    if tokens.dark {
        [1.0, 1.0, 1.0, alpha]
    } else {
        [0.08, 0.12, 0.20, alpha * 1.15]
    }
}

/// Theme-aware low-contrast hairline stroke/divider color.
pub fn hairline_color(tokens: &ThemeTokens, alpha: f32) -> [f32; 4] {
    if tokens.oled_pure {
        [1.0, 1.0, 1.0, alpha * 0.65]
    } else if tokens.dark {
        [1.0, 1.0, 1.0, alpha]
    } else {
        [0.06, 0.10, 0.18, alpha * 1.35]
    }
}

pub fn draw_hairline_h(ctx: &ID2D1DeviceContext, x: f32, y: f32, width: f32, color: [f32; 4]) {
    if width <= 0.5 || color[3] <= 0.001 {
        return;
    }
    draw_glass_pill(ctx, [x, y, width, 1.0], 0.5, color, [0.0; 4], 0.0);
}

pub fn draw_hairline_v(ctx: &ID2D1DeviceContext, x: f32, y: f32, height: f32, color: [f32; 4]) {
    if height <= 0.5 || color[3] <= 0.001 {
        return;
    }
    draw_glass_pill(ctx, [x, y, 1.0, height], 0.5, color, [0.0; 4], 0.0);
}

/// Draws a sleek Apple-style pill toggle switch with circular thumb.
pub fn draw_toggle_switch(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    on: bool,
    accent: [f32; 4],
    tokens: &ThemeTokens,
) {
    draw_toggle_switch_animated(ctx, rect, if on { 1.0 } else { 0.0 }, accent, tokens);
}

/// Draws an animated pill toggle switch whose state interpolates smoothly (`0.0` = off, `1.0` = on).
pub fn draw_toggle_switch_animated(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    progress: f32,
    accent: [f32; 4],
    tokens: &ThemeTokens,
) {
    let t = progress.clamp(0.0, 1.0);
    let h = rect[3].max(16.0);
    let w = rect[2].max(h * 1.65);
    let r = h * 0.5;
    let off_fill = surface_fill(tokens, 0.14);
    let off_border = hairline_color(tokens, 0.16);
    let on_fill = [accent[0], accent[1], accent[2], 0.88];
    let on_border = [accent[0], accent[1], accent[2], 0.95];

    let lerp4 = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]
    };
    let track_fill = lerp4(off_fill, on_fill);
    let track_border = lerp4(off_border, on_border);
    draw_glass_pill(ctx, [rect[0], rect[1], w, h], r, track_fill, track_border, 0.8);

    let thumb_pad = 2.5;
    let thumb_d = (h - thumb_pad * 2.0).max(8.0);
    let thumb_x = rect[0] + thumb_pad + (w - thumb_d - thumb_pad * 2.0) * t;
    let thumb_y = rect[1] + thumb_pad;
    let thumb_col = if t > 0.5 || tokens.dark {
        [0.98, 0.99, 1.0, 0.96]
    } else {
        [1.0, 1.0, 1.0, 0.98]
    };
    draw_glass_pill(
        ctx,
        [thumb_x, thumb_y, thumb_d, thumb_d],
        thumb_d * 0.5,
        thumb_col,
        [0.0, 0.0, 0.0, 0.10],
        0.5,
    );
}
