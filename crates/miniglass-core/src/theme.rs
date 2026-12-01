use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let s = hex.trim().trim_start_matches('#');
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&s[2..4], 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&s[4..6], 16).ok()? as f32 / 255.0;
                Some(Self::new(r, g, b, 1.0))
            }
            8 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&s[2..4], 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&s[4..6], 16).ok()? as f32 / 255.0;
                let a = u8::from_str_radix(&s[6..8], 16).ok()? as f32 / 255.0;
                Some(Self::new(r, g, b, a))
            }
            _ => None,
        }
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeTokens {
    pub id: String,
    pub name: String,
    pub dark: bool,
    pub tint: [f32; 4],
    pub card_tint: [f32; 4],
    pub specular: [f32; 4],
    pub text_primary: [f32; 4],
    pub text_secondary: [f32; 4],
    pub default_accent: [f32; 4],
    pub refraction_strength: f32,
    pub chromatic_strength: f32,
    pub blur_radius: f32,
    pub corner_radius: f32,
    pub oled_pure: bool,
}

impl ThemeTokens {
    pub fn from_preset(id: crate::config::ThemeId) -> Self {
        let raw = match id {
            crate::config::ThemeId::LiquidGlass => {
                include_str!("../../../assets/themes/liquid_glass.json")
            }
            crate::config::ThemeId::FrostedMatte => {
                include_str!("../../../assets/themes/frosted_matte.json")
            }
            crate::config::ThemeId::OledPure => {
                include_str!("../../../assets/themes/oled_pure.json")
            }
            crate::config::ThemeId::CrystalLight => {
                include_str!("../../../assets/themes/crystal_light.json")
            }
        };
        serde_json::from_str(raw).expect("embedded theme preset json must be valid")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AdaptivePalette {
    pub accent: Rgba,
    pub secondary: Rgba,
    pub average_luminance: f32,
}

impl Default for AdaptivePalette {
    fn default() -> Self {
        Self {
            accent: Rgba::new(0.42, 0.73, 0.98, 0.92),
            secondary: Rgba::new(0.24, 0.45, 0.88, 0.85),
            average_luminance: 0.35,
        }
    }
}

/// Extracts a vibrant adaptive accent + secondary color from an RGBA8 pixel buffer
/// (downsampled by stride for sub-millisecond performance).
pub fn extract_adaptive_palette(rgba: &[u8], width: u32, height: u32) -> AdaptivePalette {
    if rgba.len() < 4 || width == 0 || height == 0 {
        return AdaptivePalette::default();
    }
    let pixel_count = (rgba.len() / 4).min((width as usize) * (height as usize));
    let step = (pixel_count / 1200).max(1);

    // 12 hue buckets x weighted saturation score
    let mut hue_r = [0.0f64; 12];
    let mut hue_g = [0.0f64; 12];
    let mut hue_b = [0.0f64; 12];
    let mut hue_w = [0.0f64; 12];
    let mut lum_sum = 0.0f64;
    let mut samples = 0usize;

    let mut i = 0usize;
    while i < pixel_count {
        let base = i * 4;
        let r = rgba[base] as f64 / 255.0;
        let g = rgba[base + 1] as f64 / 255.0;
        let b = rgba[base + 2] as f64 / 255.0;

        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        lum_sum += lum;
        samples += 1;

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let sat = if max > 1e-4 { delta / max } else { 0.0 };

        if delta > 0.05 {
            let mut h = if (max - r).abs() < 1e-6 {
                ((g - b) / delta) % 6.0
            } else if (max - g).abs() < 1e-6 {
                (b - r) / delta + 2.0
            } else {
                (r - g) / delta + 4.0
            };
            if h < 0.0 {
                h += 6.0;
            }
            let bucket = ((h * 2.0).floor() as usize).min(11);
            // Prefer vibrant mid-bright pixels over dark/washed-out ones
            let weight = sat * (1.0 - (lum - 0.55).abs()).max(0.15);
            hue_r[bucket] += r * weight;
            hue_g[bucket] += g * weight;
            hue_b[bucket] += b * weight;
            hue_w[bucket] += weight;
        }

        i += step;
    }

    let avg_lum = if samples > 0 {
        (lum_sum / samples as f64) as f32
    } else {
        0.35
    };

    let mut best_idx = 0usize;
    let mut second_idx = 1usize;
    for idx in 0..12 {
        if hue_w[idx] > hue_w[best_idx] {
            second_idx = best_idx;
            best_idx = idx;
        } else if idx != best_idx && hue_w[idx] > hue_w[second_idx] {
            second_idx = idx;
        }
    }

    let make_color = |idx: usize, fallback: Rgba| -> Rgba {
        let w = hue_w[idx];
        if w > 1e-4 {
            let mut r = (hue_r[idx] / w) as f32;
            let mut g = (hue_g[idx] / w) as f32;
            let mut b = (hue_b[idx] / w) as f32;
            // Lift overly dark accents so glass rim highlights remain luminous
            let max_c = r.max(g).max(b);
            if max_c < 0.45 && max_c > 0.01 {
                let boost = 0.65 / max_c;
                r = (r * boost).min(1.0);
                g = (g * boost).min(1.0);
                b = (b * boost).min(1.0);
            }
            Rgba::new(r, g, b, 0.92)
        } else {
            fallback
        }
    };

    let def = AdaptivePalette::default();
    AdaptivePalette {
        accent: make_color(best_idx, def.accent),
        secondary: make_color(second_idx, def.secondary),
        average_luminance: avg_lum,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ThemeId;

    #[test]
    fn all_embedded_themes_parse_cleanly() {
        for id in ThemeId::all() {
            let t = ThemeTokens::from_preset(id);
            assert!(!t.name.is_empty());
            assert!(t.corner_radius > 0.0);
        }
        assert!(ThemeTokens::from_preset(ThemeId::OledPure).oled_pure);
    }

    #[test]
    fn adaptive_palette_detects_cyan_sky() {
        // 4x4 bright sky cyan image
        let mut buf = Vec::with_capacity(4 * 4 * 4);
        for _ in 0..16 {
            buf.extend_from_slice(&[64, 185, 248, 255]);
        }
        let pal = extract_adaptive_palette(&buf, 4, 4);
        assert!(pal.accent.b > pal.accent.r);
        assert!(pal.accent.g > pal.accent.r);
    }
}
