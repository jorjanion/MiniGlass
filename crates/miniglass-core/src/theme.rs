use crate::config::{GlassOpacityConfig, MiniGlassConfig, ThemeId};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeGlassPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub master: f32,
    pub dock: f32,
    pub widgets: f32,
    pub launcher: f32,
    pub popups: f32,
    pub context_menu: f32,
    pub settings: f32,
}

impl ThemeGlassPreset {
    pub fn to_glass_config(self) -> GlassOpacityConfig {
        GlassOpacityConfig {
            sync_all: false,
            master: self.master,
            dock: self.dock,
            widgets: self.widgets,
            launcher: self.launcher,
            popups: self.popups,
            context_menu: self.context_menu,
            settings: self.settings,
        }
    }

    pub fn matches(self, g: &GlassOpacityConfig) -> bool {
        let eps = 0.015;
        !g.sync_all
            && (g.effective_dock() - self.dock).abs() <= eps
            && (g.effective_widgets() - self.widgets).abs() <= eps
            && (g.effective_launcher() - self.launcher).abs() <= eps
            && (g.effective_popups() - self.popups).abs() <= eps
            && (g.effective_context_menu() - self.context_menu).abs() <= eps
            && (g.effective_settings() - self.settings).abs() <= eps
    }
}

const LIQUID_GLASS_PRESETS: [ThemeGlassPreset; 3] = [
    ThemeGlassPreset {
        id: "lg_clear",
        name: "Clear Glass",
        subtitle: "Airy refractive translucency",
        master: 0.56,
        dock: 0.42,
        widgets: 0.45,
        launcher: 0.72,
        popups: 0.72,
        context_menu: 0.74,
        settings: 0.76,
    },
    ThemeGlassPreset {
        id: "lg_balanced",
        name: "Balanced Liquid",
        subtitle: "Recommended everyday clarity",
        master: 0.74,
        dock: 0.62,
        widgets: 0.62,
        launcher: 0.84,
        popups: 0.84,
        context_menu: 0.86,
        settings: 0.86,
    },
    ThemeGlassPreset {
        id: "lg_deep",
        name: "Deep Refraction",
        subtitle: "Rich contrast over bright walls",
        master: 0.86,
        dock: 0.78,
        widgets: 0.80,
        launcher: 0.92,
        popups: 0.92,
        context_menu: 0.93,
        settings: 0.94,
    },
];

const FROSTED_MATTE_PRESETS: [ThemeGlassPreset; 3] = [
    ThemeGlassPreset {
        id: "fm_mist",
        name: "Soft Mist",
        subtitle: "Light diffused matte veil",
        master: 0.68,
        dock: 0.58,
        widgets: 0.60,
        launcher: 0.78,
        popups: 0.80,
        context_menu: 0.82,
        settings: 0.82,
    },
    ThemeGlassPreset {
        id: "fm_studio",
        name: "Studio Matte",
        subtitle: "Balanced calm focus",
        master: 0.82,
        dock: 0.74,
        widgets: 0.74,
        launcher: 0.88,
        popups: 0.88,
        context_menu: 0.90,
        settings: 0.90,
    },
    ThemeGlassPreset {
        id: "fm_solid",
        name: "Solid Slate",
        subtitle: "High-opacity matte surfaces",
        master: 0.93,
        dock: 0.90,
        widgets: 0.90,
        launcher: 0.96,
        popups: 0.96,
        context_menu: 0.96,
        settings: 0.96,
    },
];

const OLED_PURE_PRESETS: [ThemeGlassPreset; 3] = [
    ThemeGlassPreset {
        id: "oled_stealth",
        name: "Stealth Glass",
        subtitle: "Subtle dark tint on OLED",
        master: 0.80,
        dock: 0.72,
        widgets: 0.74,
        launcher: 0.86,
        popups: 0.86,
        context_menu: 0.88,
        settings: 0.88,
    },
    ThemeGlassPreset {
        id: "oled_true",
        name: "True Black",
        subtitle: "Recommended deep OLED contrast",
        master: 0.92,
        dock: 0.88,
        widgets: 0.88,
        launcher: 0.94,
        popups: 0.94,
        context_menu: 0.95,
        settings: 0.95,
    },
    ThemeGlassPreset {
        id: "oled_void",
        name: "Pitch Void",
        subtitle: "Near-pure #000000 canvas",
        master: 0.99,
        dock: 0.98,
        widgets: 0.98,
        launcher: 1.00,
        popups: 1.00,
        context_menu: 1.00,
        settings: 1.00,
    },
];

const CRYSTAL_LIGHT_PRESETS: [ThemeGlassPreset; 3] = [
    ThemeGlassPreset {
        id: "cl_airy",
        name: "Airy Crystal",
        subtitle: "Luminous daylight transparency",
        master: 0.62,
        dock: 0.48,
        widgets: 0.50,
        launcher: 0.76,
        popups: 0.76,
        context_menu: 0.78,
        settings: 0.80,
    },
    ThemeGlassPreset {
        id: "cl_daylight",
        name: "Daylight Frost",
        subtitle: "Balanced light readability",
        master: 0.78,
        dock: 0.68,
        widgets: 0.68,
        launcher: 0.86,
        popups: 0.86,
        context_menu: 0.88,
        settings: 0.88,
    },
    ThemeGlassPreset {
        id: "cl_porcelain",
        name: "Porcelain Solid",
        subtitle: "Clean crisp porcelain finish",
        master: 0.90,
        dock: 0.84,
        widgets: 0.84,
        launcher: 0.94,
        popups: 0.94,
        context_menu: 0.95,
        settings: 0.95,
    },
];

pub fn glass_presets_for_theme(theme: ThemeId) -> &'static [ThemeGlassPreset] {
    match theme {
        ThemeId::LiquidGlass => &LIQUID_GLASS_PRESETS,
        ThemeId::FrostedMatte => &FROSTED_MATTE_PRESETS,
        ThemeId::OledPure => &OLED_PURE_PRESETS,
        ThemeId::CrystalLight => &CRYSTAL_LIGHT_PRESETS,
    }
}

pub fn recommended_glass_preset(theme: ThemeId) -> &'static ThemeGlassPreset {
    &glass_presets_for_theme(theme)[1]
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

pub fn user_themes_dir() -> PathBuf {
    MiniGlassConfig::config_dir().join("themes")
}

fn theme_file_slug(id: &str) -> String {
    crate::profiles::profile_slug(id)
}

pub fn list_user_themes_in(dir: &Path) -> Vec<ThemeTokens> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut themes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            match fs::read_to_string(&path) {
                Ok(raw) => match serde_json::from_str::<ThemeTokens>(&raw) {
                    Ok(mut tok) => {
                        if tok.id.trim().is_empty() {
                            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                tok.id = stem.to_string();
                            }
                        }
                        themes.push(tok);
                    }
                    Err(err) => {
                        tracing::warn!("Skipping malformed user theme {}: {err}", path.display());
                    }
                },
                Err(err) => {
                    tracing::warn!("Failed reading user theme {}: {err}", path.display());
                }
            }
        }
    }
    themes.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
    });
    themes
}

pub fn list_user_themes() -> Vec<ThemeTokens> {
    list_user_themes_in(&user_themes_dir())
}

pub fn load_user_theme_in(dir: &Path, id: &str) -> Option<ThemeTokens> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slug = theme_file_slug(trimmed);
    let direct = dir.join(format!("{slug}.json"));
    if direct.is_file() {
        if let Ok(raw) = fs::read_to_string(&direct) {
            if let Ok(tok) = serde_json::from_str::<ThemeTokens>(&raw) {
                return Some(tok);
            }
        }
    }
    list_user_themes_in(dir)
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(trimmed) || theme_file_slug(&t.id) == slug)
}

pub fn load_user_theme(id: &str) -> Option<ThemeTokens> {
    load_user_theme_in(&user_themes_dir(), id)
}

pub fn save_user_theme_json_in(dir: &Path, tokens: &ThemeTokens) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let slug = if tokens.id.trim().is_empty() {
        theme_file_slug(&tokens.name)
    } else {
        theme_file_slug(&tokens.id)
    };
    let path = dir.join(format!("{slug}.json"));
    let json = serde_json::to_string_pretty(tokens)?;
    let tmp = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
        let dst: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        if let Err(err) = unsafe {
            MoveFileExW(
                PCWSTR(src.as_ptr()),
                PCWSTR(dst.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } {
            let _ = fs::remove_file(&tmp);
            return Err(anyhow::anyhow!(
                "atomic theme save to {} failed: {err}",
                path.display()
            ));
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(&tmp, &path)?;
    }
    Ok(path)
}

pub fn save_user_theme_json(tokens: &ThemeTokens) -> anyhow::Result<PathBuf> {
    save_user_theme_json_in(&user_themes_dir(), tokens)
}

pub fn resolve_theme_tokens_in(dir: &Path, cfg: &MiniGlassConfig) -> ThemeTokens {
    if let Some(ref custom_id) = cfg.active_custom_theme {
        if let Some(tokens) = load_user_theme_in(dir, custom_id) {
            return tokens;
        }
    }
    ThemeTokens::from_preset(cfg.theme)
}

pub fn resolve_theme_tokens(cfg: &MiniGlassConfig) -> ThemeTokens {
    resolve_theme_tokens_in(&user_themes_dir(), cfg)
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

    #[test]
    fn theme_glass_presets_are_valid_and_round_trip() {
        for theme in ThemeId::all() {
            let presets = glass_presets_for_theme(theme);
            assert_eq!(presets.len(), 3);
            for p in presets {
                assert!(!p.name.is_empty());
                for v in [
                    p.master,
                    p.dock,
                    p.widgets,
                    p.launcher,
                    p.popups,
                    p.context_menu,
                    p.settings,
                ] {
                    assert!((0.0..=1.0).contains(&v));
                }
                let cfg = p.to_glass_config();
                assert!(p.matches(&cfg));
            }
            let rec = recommended_glass_preset(theme);
            assert!(rec.matches(&rec.to_glass_config()));
        }
    }

    #[test]
    fn user_themes_save_list_load_and_resolve_with_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_user_themes_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let mut custom = ThemeTokens::from_preset(ThemeId::LiquidGlass);
        custom.id = "aurora_violet".into();
        custom.name = "Aurora Violet".into();
        custom.default_accent = [0.72, 0.36, 0.98, 0.95];

        let saved_path = save_user_theme_json_in(&dir, &custom).expect("save user theme");
        assert!(saved_path.exists());
        assert_eq!(saved_path.file_name().and_then(|s| s.to_str()), Some("aurora_violet.json"));

        // Malformed JSON alongside valid theme must be ignored safely
        fs::write(dir.join("broken.json"), "{ invalid json").expect("write broken json");

        let listed = list_user_themes_in(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], custom);

        let loaded = load_user_theme_in(&dir, "aurora_violet").expect("load user theme");
        assert_eq!(loaded, custom);

        let mut cfg = MiniGlassConfig {
            theme: ThemeId::OledPure,
            active_custom_theme: Some("aurora_violet".into()),
            ..Default::default()
        };
        assert_eq!(resolve_theme_tokens_in(&dir, &cfg), custom);

        // Missing custom theme falls back cleanly to built-in preset
        cfg.active_custom_theme = Some("does_not_exist".into());
        assert_eq!(
            resolve_theme_tokens_in(&dir, &cfg),
            ThemeTokens::from_preset(ThemeId::OledPure)
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
