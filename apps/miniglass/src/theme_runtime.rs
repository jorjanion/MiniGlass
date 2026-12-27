use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use miniglass_core::{
    evaluate_battery_policy, resolve_effective_theme_with_battery, resolve_theme_tokens,
    AccentMode, BatteryAutomationEffect, MiniGlassConfig, MonitorInfo, Rgba, SystemBatteryStatus,
    ThemeId, ThemeScheduleMode, ThemeTokens,
};
use miniglass_dock::DockController;
use miniglass_render::{load_native_wallpaper_backdrops, RenderDevice};
use miniglass_wallpaper::WallpaperController;
use miniglass_widgets::WidgetsController;

use crate::onboarding::OnboardingWindow;
use crate::settings_ui::SettingsWindow;
use crate::tiling_overlay::TilingOverlay;

pub(crate) type BackdropCfgKey = (
    bool,
    ThemeId,
    miniglass_core::config::WallpaperPackMode,
    String,
);

pub(crate) type CustomThemeCache = Option<(String, Option<(u64, u128)>, ThemeTokens)>;

pub(crate) fn file_stamp(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), modified))
}

pub(crate) fn custom_theme_file_stamp(custom_id: &str) -> Option<(u64, u128)> {
    let dir = miniglass_core::user_themes_dir();
    let slug: String = custom_id
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !slug.is_empty() {
        let direct = dir.join(format!("{slug}.json"));
        if let Some(stamp) = file_stamp(&direct) {
            return Some(stamp);
        }
    }
    file_stamp(&dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeWallpaperSig {
    pub path: String,
    pub file_stamp: Option<(u64, u128)>,
    pub transcoded_stamp: Option<(u64, u128)>,
}

pub(crate) fn native_wallpaper_signature() -> NativeWallpaperSig {
    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    let path = if ok {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    } else {
        String::new()
    };
    let file_stamp_val = if path.is_empty() {
        None
    } else {
        file_stamp(Path::new(&path))
    };
    let transcoded_stamp = std::env::var_os("APPDATA").and_then(|appdata| {
        let p = PathBuf::from(appdata).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
        file_stamp(&p)
    });
    NativeWallpaperSig {
        path,
        file_stamp: file_stamp_val,
        transcoded_stamp,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_clean_backdrops(
    cfg: &MiniGlassConfig,
    device: &RenderDevice,
    monitors: &[MonitorInfo],
    wallpaper: &WallpaperController,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
) -> bool {
    let mbs = if cfg.wallpaper.enabled {
        wallpaper.monitor_backdrops()
    } else {
        load_native_wallpaper_backdrops(device, monitors)
    };
    if mbs.is_empty() {
        return false;
    }
    dock.apply_monitor_backdrops(cfg, &mbs);
    widgets.apply_monitor_backdrops(&mbs);
    settings.apply_monitor_backdrops(&mbs);
    onboarding.apply_monitor_backdrops(&mbs);
    tiling_overlay.apply_monitor_backdrops(&mbs);
    true
}

pub(crate) fn schedule_backdrop_refresh(
    queue: &mut Vec<Instant>,
    now: Instant,
    with_fade_followup: bool,
) {
    let push_coalesced = |q: &mut Vec<Instant>, target: Instant, window_ms: u64| {
        if !q.iter().any(|&t| {
            t.saturating_duration_since(target) < Duration::from_millis(window_ms)
                && target.saturating_duration_since(t) < Duration::from_millis(window_ms)
        }) {
            q.push(target);
        }
    };
    let first = now + Duration::from_millis(if with_fade_followup { 30 } else { 20 });
    push_coalesced(queue, first, 25);
    if with_fade_followup {
        push_coalesced(queue, now + Duration::from_millis(260), 80);
        push_coalesced(queue, now + Duration::from_millis(620), 80);
    }
    queue.sort();
    queue.truncate(3);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn refresh_backdrops_if_changed(
    now: Instant,
    cfg: &MiniGlassConfig,
    device: &RenderDevice,
    monitors: &[MonitorInfo],
    wallpaper: &WallpaperController,
    dock: &mut DockController,
    widgets: &mut WidgetsController,
    settings: &mut SettingsWindow,
    onboarding: &mut OnboardingWindow,
    tiling_overlay: &mut TilingOverlay,
    last_backdrop_cfg_key: &mut BackdropCfgKey,
    pending_backdrop_refreshes: &mut Vec<Instant>,
) {
    let next_backdrop_cfg_key = (
        cfg.wallpaper.enabled,
        cfg.theme,
        cfg.wallpaper.pack_mode,
        cfg.wallpaper.folder_path.clone(),
    );
    if next_backdrop_cfg_key != *last_backdrop_cfg_key {
        *last_backdrop_cfg_key = next_backdrop_cfg_key;
        if !apply_clean_backdrops(
            cfg,
            device,
            monitors,
            wallpaper,
            dock,
            widgets,
            settings,
            onboarding,
            tiling_overlay,
        ) && !cfg.wallpaper.enabled
        {
            schedule_backdrop_refresh(pending_backdrop_refreshes, now, false);
        }
    }
}

pub(crate) fn current_local_hour() -> u8 {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (st.wHour % 24) as u8
}

fn apply_battery_blur_policy(tokens: &mut ThemeTokens, reduce_blur: bool) {
    if reduce_blur {
        tokens.blur_radius = (tokens.blur_radius * 0.45).clamp(0.0, 8.0);
    }
}

pub(crate) fn resolve_target_tokens_with_loader<F>(
    cfg: &MiniGlassConfig,
    local_hour: u8,
    windows_light_theme: Option<bool>,
    sys_battery: SystemBatteryStatus,
    load_custom: F,
) -> (ThemeTokens, BatteryAutomationEffect)
where
    F: FnOnce(&MiniGlassConfig) -> ThemeTokens,
{
    let battery_policy = evaluate_battery_policy(cfg, sys_battery);
    let effective_theme =
        resolve_effective_theme_with_battery(cfg, local_hour, windows_light_theme, sys_battery);
    let mut target_tokens = if let Some(override_theme) = battery_policy.override_theme {
        ThemeTokens::from_preset(override_theme)
    } else if cfg.automation.theme_schedule_mode == ThemeScheduleMode::Manual
        && cfg.active_custom_theme.is_some()
    {
        load_custom(cfg)
    } else {
        ThemeTokens::from_preset(effective_theme)
    };
    apply_battery_blur_policy(&mut target_tokens, battery_policy.reduce_blur);
    (target_tokens, battery_policy)
}

pub(crate) fn resolve_frame_theme_and_battery(
    cfg: &MiniGlassConfig,
    local_hour: u8,
    windows_light_theme: Option<bool>,
    sys_battery: SystemBatteryStatus,
    custom_theme_cache: &mut CustomThemeCache,
) -> (ThemeTokens, BatteryAutomationEffect) {
    resolve_target_tokens_with_loader(cfg, local_hour, windows_light_theme, sys_battery, |c| {
        if let Some(ref custom_id) = c.active_custom_theme {
            if let Some((cached_id, _, cached_tokens)) = custom_theme_cache.as_ref() {
                if cached_id == custom_id {
                    return cached_tokens.clone();
                }
            }
            let stamp = custom_theme_file_stamp(custom_id);
            let loaded = resolve_theme_tokens(c);
            *custom_theme_cache = Some((custom_id.clone(), stamp, loaded.clone()));
            return loaded;
        }
        *custom_theme_cache = None;
        ThemeTokens::from_preset(c.theme)
    })
}

fn lerp_f32(cur: &mut f32, target: f32, rate: f32) -> bool {
    let diff = (target - *cur).abs();
    if diff > 0.002 {
        *cur += (target - *cur) * rate;
        if (target - *cur).abs() <= 0.002 {
            *cur = target;
            false
        } else {
            true
        }
    } else {
        *cur = target;
        false
    }
}

fn lerp_rgba(cur: &mut [f32; 4], target: [f32; 4], rate: f32) -> bool {
    let mut anim = false;
    for i in 0..4 {
        anim |= lerp_f32(&mut cur[i], target[i], rate);
    }
    anim
}

pub(crate) struct ThemeAnimator {
    pub tokens: ThemeTokens,
    pub accent: [f32; 4],
}

impl ThemeAnimator {
    pub(crate) fn new(tokens: ThemeTokens, accent: [f32; 4]) -> Self {
        Self { tokens, accent }
    }

    pub(crate) fn step(&mut self, target: &ThemeTokens, target_accent: [f32; 4], dt: f32) -> bool {
        let rate = 1.0 - (-14.0 * dt.clamp(0.001, 0.05)).exp();
        let mut anim = false;
        self.tokens.id = target.id.clone();
        self.tokens.name = target.name.clone();
        self.tokens.dark = target.dark;
        self.tokens.oled_pure = target.oled_pure;
        anim |= lerp_rgba(&mut self.tokens.tint, target.tint, rate);
        anim |= lerp_rgba(&mut self.tokens.card_tint, target.card_tint, rate);
        anim |= lerp_rgba(&mut self.tokens.specular, target.specular, rate);
        anim |= lerp_rgba(&mut self.tokens.text_primary, target.text_primary, rate);
        anim |= lerp_rgba(&mut self.tokens.text_secondary, target.text_secondary, rate);
        anim |= lerp_rgba(&mut self.tokens.default_accent, target.default_accent, rate);
        anim |= lerp_f32(
            &mut self.tokens.refraction_strength,
            target.refraction_strength,
            rate,
        );
        anim |= lerp_f32(
            &mut self.tokens.chromatic_strength,
            target.chromatic_strength,
            rate,
        );
        anim |= lerp_f32(&mut self.tokens.blur_radius, target.blur_radius, rate);
        anim |= lerp_f32(&mut self.tokens.corner_radius, target.corner_radius, rate);
        anim |= lerp_rgba(&mut self.accent, target_accent, rate);
        anim
    }
}

pub(crate) fn resolve_accent(
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    wallpaper: &WallpaperController,
) -> [f32; 4] {
    match cfg.accent_mode {
        AccentMode::AdaptiveWallpaper => {
            if cfg.wallpaper.enabled {
                wallpaper.current_palette.accent.to_array()
            } else {
                tokens.default_accent
            }
        }
        AccentMode::Manual => Rgba::from_hex(&cfg.manual_accent_hex)
            .map(|c| c.to_array())
            .unwrap_or(tokens.default_accent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_refresh_schedule_deduplicates_and_keeps_fade_followup() {
        let base = Instant::now();
        let mut q = Vec::new();
        schedule_backdrop_refresh(&mut q, base, true);
        assert_eq!(q.len(), 3);
        assert_eq!(q[0], base + Duration::from_millis(30));
        assert_eq!(q[1], base + Duration::from_millis(260));
        assert_eq!(q[2], base + Duration::from_millis(620));

        // Duplicate call within coalescing window keeps queue bounded cleanly.
        schedule_backdrop_refresh(&mut q, base + Duration::from_millis(10), true);
        assert_eq!(q.len(), 3);
    }

    #[test]
    fn target_tokens_respect_custom_theme_schedule_and_battery_policy() {
        let mut cfg = MiniGlassConfig {
            theme: ThemeId::LiquidGlass,
            active_custom_theme: Some("aurora".into()),
            ..Default::default()
        };
        cfg.automation.theme_schedule_mode = ThemeScheduleMode::Manual;

        let mut custom = ThemeTokens::from_preset(ThemeId::FrostedMatte);
        custom.id = "aurora".into();
        custom.name = "Aurora".into();
        custom.blur_radius = 24.0;

        let ac_battery = SystemBatteryStatus {
            has_battery: true,
            percent: 80,
            ac_online: true,
            is_charging: false,
            battery_saver: false,
            remaining_secs: None,
            power_mode: miniglass_core::PowerPerformanceMode::Balanced,
            ..Default::default()
        };

        let (tokens, policy) = resolve_target_tokens_with_loader(
            &cfg,
            14,
            Some(true),
            ac_battery,
            |_| custom.clone(),
        );
        assert_eq!(tokens.id, "aurora");
        assert!(!policy.active);
        assert_eq!(tokens.blur_radius, 24.0);

        // Battery saver with reduce_blur + override_theme overrides custom theme without mutating cfg
        cfg.automation.battery_saver_enabled = true;
        cfg.automation.battery_reduce_blur = true;
        cfg.automation.battery_pause_wallpaper_rotation = true;
        cfg.automation.battery_target_theme = Some(ThemeId::OledPure);

        let on_battery = SystemBatteryStatus {
            ac_online: false,
            ..ac_battery
        };
        let (bat_tokens, bat_policy) = resolve_target_tokens_with_loader(
            &cfg,
            14,
            Some(true),
            on_battery,
            |_| custom.clone(),
        );
        assert!(bat_policy.active);
        assert!(bat_policy.pause_wallpaper_rotation);
        assert!(bat_policy.reduce_blur);
        assert_eq!(bat_tokens.id, ThemeTokens::from_preset(ThemeId::OledPure).id);
        assert!(bat_tokens.blur_radius <= 8.0);
        assert_eq!(cfg.theme, ThemeId::LiquidGlass);
        assert_eq!(cfg.active_custom_theme.as_deref(), Some("aurora"));

        // Without override_theme, reduce_blur lowers custom blur radius safely
        cfg.automation.battery_target_theme = None;
        let (reduced_custom, _) = resolve_target_tokens_with_loader(
            &cfg,
            14,
            Some(true),
            on_battery,
            |_| custom.clone(),
        );
        assert_eq!(reduced_custom.id, "aurora");
        assert!(reduced_custom.blur_radius < custom.blur_radius);
        assert!(reduced_custom.blur_radius <= 8.0);
    }
}
