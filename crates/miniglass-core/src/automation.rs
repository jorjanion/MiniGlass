use crate::config::{MiniGlassConfig, ThemeId, ThemeScheduleMode};
use crate::power::SystemBatteryStatus;

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
/// Returns `Some(true)` for Light mode, `Some(false)` for Dark mode, or `None` if unavailable.
#[cfg(windows)]
pub fn query_windows_apps_use_light_theme() -> Option<bool> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        REG_DWORD, REG_VALUE_TYPE,
    };

    const SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    const VALUE: PCWSTR = w!("AppsUseLightTheme");

    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, SUBKEY, 0, KEY_QUERY_VALUE, &mut hkey).is_err() {
            return None;
        }
        let mut value_type = REG_VALUE_TYPE::default();
        let mut data: u32 = 0;
        let mut data_len: u32 = std::mem::size_of::<u32>() as u32;
        let status = RegQueryValueExW(
            hkey,
            VALUE,
            None,
            Some(&mut value_type),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut data_len),
        );
        let _ = RegCloseKey(hkey);
        if status.is_ok() && value_type == REG_DWORD && data_len == 4 {
            Some(data != 0)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn query_windows_apps_use_light_theme() -> Option<bool> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BatteryAutomationEffect {
    pub active: bool,
    pub reduce_blur: bool,
    pub pause_wallpaper_rotation: bool,
    pub override_theme: Option<ThemeId>,
}

/// Pure function that evaluates which built-in `ThemeId` should be active given the
/// automation schedule, current local hour (`0..=23`), and optional Windows light-theme flag.
pub fn evaluate_effective_theme(
    cfg: &MiniGlassConfig,
    local_hour: u8,
    windows_light: Option<bool>,
) -> ThemeId {
    match cfg.automation.theme_schedule_mode {
        ThemeScheduleMode::Manual => cfg.theme,
        ThemeScheduleMode::SyncWindows => match windows_light {
            Some(true) => cfg.automation.day_theme,
            Some(false) => cfg.automation.night_theme,
            None => cfg.theme,
        },
        ThemeScheduleMode::TimeOfDay => {
            let hour = local_hour % 24;
            let day_start = cfg.automation.day_start_hour % 24;
            let night_start = cfg.automation.night_start_hour % 24;
            if day_start == night_start {
                return cfg.theme;
            }
            let is_day = if day_start < night_start {
                hour >= day_start && hour < night_start
            } else {
                hour >= day_start || hour < night_start
            };
            if is_day {
                cfg.automation.day_theme
            } else {
                cfg.automation.night_theme
            }
        }
    }
}

/// Pure function that evaluates battery-saver visual/performance overrides for the current
/// system battery status.
pub fn evaluate_battery_policy(
    cfg: &MiniGlassConfig,
    sys_battery: SystemBatteryStatus,
) -> BatteryAutomationEffect {
    if !cfg.automation.battery_saver_enabled || !sys_battery.has_battery {
        return BatteryAutomationEffect::default();
    }
    let should_activate = !sys_battery.ac_online || sys_battery.battery_saver;
    if !should_activate {
        return BatteryAutomationEffect::default();
    }
    BatteryAutomationEffect {
        active: true,
        reduce_blur: cfg.automation.battery_reduce_blur,
        pause_wallpaper_rotation: cfg.automation.battery_pause_wallpaper_rotation,
        override_theme: cfg.automation.battery_target_theme,
    }
}

/// Evaluates the effective theme combining schedule automation and any active battery override.
pub fn resolve_effective_theme_with_battery(
    cfg: &MiniGlassConfig,
    local_hour: u8,
    windows_light: Option<bool>,
    sys_battery: SystemBatteryStatus,
) -> ThemeId {
    let battery_effect = evaluate_battery_policy(cfg, sys_battery);
    if let Some(theme) = battery_effect.override_theme {
        return theme;
    }
    evaluate_effective_theme(cfg, local_hour, windows_light)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::PowerPerformanceMode;

    #[test]
    fn manual_mode_always_returns_configured_theme() {
        let mut cfg = MiniGlassConfig {
            theme: ThemeId::OledPure,
            ..Default::default()
        };
        cfg.automation.theme_schedule_mode = ThemeScheduleMode::Manual;

        assert_eq!(evaluate_effective_theme(&cfg, 12, Some(true)), ThemeId::OledPure);
        assert_eq!(evaluate_effective_theme(&cfg, 23, Some(false)), ThemeId::OledPure);
        assert_eq!(evaluate_effective_theme(&cfg, 3, None), ThemeId::OledPure);
    }

    #[test]
    fn sync_windows_mode_follows_light_dark_and_falls_back_on_none() {
        let mut cfg = MiniGlassConfig {
            theme: ThemeId::FrostedMatte,
            ..Default::default()
        };
        cfg.automation.theme_schedule_mode = ThemeScheduleMode::SyncWindows;
        cfg.automation.day_theme = ThemeId::CrystalLight;
        cfg.automation.night_theme = ThemeId::OledPure;

        assert_eq!(
            evaluate_effective_theme(&cfg, 22, Some(true)),
            ThemeId::CrystalLight
        );
        assert_eq!(
            evaluate_effective_theme(&cfg, 10, Some(false)),
            ThemeId::OledPure
        );
        assert_eq!(
            evaluate_effective_theme(&cfg, 10, None),
            ThemeId::FrostedMatte
        );
    }

    #[test]
    fn time_of_day_mode_handles_normal_wraparound_and_equal_boundaries() {
        let mut cfg = MiniGlassConfig {
            theme: ThemeId::FrostedMatte,
            ..Default::default()
        };
        cfg.automation.theme_schedule_mode = ThemeScheduleMode::TimeOfDay;
        cfg.automation.day_theme = ThemeId::CrystalLight;
        cfg.automation.night_theme = ThemeId::LiquidGlass;
        cfg.automation.day_start_hour = 7;
        cfg.automation.night_start_hour = 19;

        assert_eq!(evaluate_effective_theme(&cfg, 6, None), ThemeId::LiquidGlass);
        assert_eq!(evaluate_effective_theme(&cfg, 7, None), ThemeId::CrystalLight);
        assert_eq!(evaluate_effective_theme(&cfg, 18, None), ThemeId::CrystalLight);
        assert_eq!(evaluate_effective_theme(&cfg, 19, None), ThemeId::LiquidGlass);
        assert_eq!(evaluate_effective_theme(&cfg, 0, None), ThemeId::LiquidGlass);
        assert_eq!(evaluate_effective_theme(&cfg, 23, None), ThemeId::LiquidGlass);

        // Wraparound schedule (e.g. night-shift user: day 20..06)
        cfg.automation.day_start_hour = 20;
        cfg.automation.night_start_hour = 6;
        assert_eq!(evaluate_effective_theme(&cfg, 20, None), ThemeId::CrystalLight);
        assert_eq!(evaluate_effective_theme(&cfg, 2, None), ThemeId::CrystalLight);
        assert_eq!(evaluate_effective_theme(&cfg, 6, None), ThemeId::LiquidGlass);
        assert_eq!(evaluate_effective_theme(&cfg, 15, None), ThemeId::LiquidGlass);

        // Equal boundaries fall back to manual theme
        cfg.automation.day_start_hour = 8;
        cfg.automation.night_start_hour = 8;
        assert_eq!(evaluate_effective_theme(&cfg, 8, None), ThemeId::FrostedMatte);
    }

    #[test]
    fn battery_policy_respects_toggle_ac_status_and_battery_saver() {
        let mut cfg = MiniGlassConfig::default();
        cfg.automation.battery_saver_enabled = true;
        cfg.automation.battery_reduce_blur = true;
        cfg.automation.battery_pause_wallpaper_rotation = true;
        cfg.automation.battery_target_theme = Some(ThemeId::OledPure);

        let desktop = SystemBatteryStatus {
            has_battery: false,
            percent: 0,
            ac_online: true,
            is_charging: false,
            battery_saver: false,
            remaining_secs: None,
            power_mode: PowerPerformanceMode::Balanced,
            ..Default::default()
        };
        assert!(!evaluate_battery_policy(&cfg, desktop).active);

        let laptop_ac = SystemBatteryStatus {
            has_battery: true,
            percent: 90,
            ac_online: true,
            is_charging: true,
            battery_saver: false,
            remaining_secs: None,
            power_mode: PowerPerformanceMode::Balanced,
            ..Default::default()
        };
        assert!(!evaluate_battery_policy(&cfg, laptop_ac).active);

        let laptop_battery = SystemBatteryStatus {
            has_battery: true,
            percent: 45,
            ac_online: false,
            is_charging: false,
            battery_saver: false,
            remaining_secs: Some(7200),
            power_mode: PowerPerformanceMode::BestPowerEfficiency,
            ..Default::default()
        };
        let eff = evaluate_battery_policy(&cfg, laptop_battery);
        assert!(eff.active);
        assert!(eff.reduce_blur);
        assert!(eff.pause_wallpaper_rotation);
        assert_eq!(eff.override_theme, Some(ThemeId::OledPure));
        assert_eq!(
            resolve_effective_theme_with_battery(&cfg, 12, Some(true), laptop_battery),
            ThemeId::OledPure
        );

        let laptop_ac_saver = SystemBatteryStatus {
            battery_saver: true,
            ..laptop_ac
        };
        assert!(evaluate_battery_policy(&cfg, laptop_ac_saver).active);

        cfg.automation.battery_saver_enabled = false;
        assert!(!evaluate_battery_policy(&cfg, laptop_battery).active);
    }
}
