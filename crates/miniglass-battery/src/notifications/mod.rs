pub mod audio;
pub mod toast;

use crate::{BatteryConfig, DeviceBattery};
use miniglass_core::format_estimated_time;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct NotificationManager {
    last_alerted_level: HashMap<String, u8>,
    was_charging_below_full: HashSet<String>,
    alerted_full_charge: HashSet<String>,
}

impl NotificationManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_and_notify(
        &mut self,
        devices: &[DeviceBattery],
        config: &BatteryConfig,
        is_fullscreen: bool,
    ) {
        for device in devices {
            if config.is_device_muted(&device.id) || !device.is_connected {
                self.last_alerted_level.remove(&device.id);
                self.was_charging_below_full.remove(&device.id);
                self.alerted_full_charge.remove(&device.id);
                continue;
            }

            if device.is_charging {
                self.last_alerted_level.remove(&device.id);
                if device.percentage < 100 {
                    self.was_charging_below_full.insert(device.id.clone());
                    self.alerted_full_charge.remove(&device.id);
                } else if config.full_charge_alert_enabled
                    && self.was_charging_below_full.contains(&device.id)
                    && !self.alerted_full_charge.contains(&device.id)
                {
                    if is_fullscreen && config.defer_alerts_in_fullscreen {
                        continue;
                    }
                    self.alerted_full_charge.insert(device.id.clone());
                    let display_name = config.get_device_display_name(&device.id, &device.name);
                    let title = format!("Battery Full: {display_name}");
                    let message = "Fully charged (100%). You can unplug the charger.";
                    if config.visual_alert_enabled {
                        toast::show_toast(&title, message, toast::ToastSeverity::Info);
                    }
                    if config.audio_alert_enabled {
                        audio::play_gentle_chime();
                    }
                }
                continue;
            } else {
                self.was_charging_below_full.remove(&device.id);
                self.alerted_full_charge.remove(&device.id);
            }

            if device.is_asleep {
                self.last_alerted_level.remove(&device.id);
                continue;
            }

            let pct = device.percentage;
            let last_level = self.last_alerted_level.get(&device.id).copied();
            let (low_threshold, critical_threshold) = config.get_device_thresholds(&device.id);

            let should_alert_critical =
                pct <= critical_threshold && last_level.is_none_or(|l| l > critical_threshold);
            let should_alert_low =
                pct <= low_threshold && last_level.is_none_or(|l| l > low_threshold);

            if (should_alert_critical || should_alert_low)
                && is_fullscreen
                && config.defer_alerts_in_fullscreen
            {
                continue;
            }

            let display_name = config.get_device_display_name(&device.id, &device.name);
            let time_info = device
                .estimated_minutes_left
                .map(|mins| format!(" ({} left)", format_estimated_time(mins)))
                .unwrap_or_default();

            if should_alert_critical {
                self.last_alerted_level.insert(device.id.clone(), pct);
                let title = format!("Critical Battery: {display_name}");
                let message = format!(
                    "Battery is at {pct}%{time_info}. Connect the charger soon."
                );

                if config.visual_alert_enabled {
                    toast::show_toast(&title, &message, toast::ToastSeverity::Critical);
                }
                if config.audio_alert_enabled {
                    audio::play_gentle_chime();
                }
            } else if should_alert_low {
                self.last_alerted_level.insert(device.id.clone(), pct);
                let title = format!("Low Battery: {display_name}");
                let message = format!(
                    "Battery has dropped to {pct}%{time_info}. Time to charge soon."
                );

                if config.visual_alert_enabled {
                    toast::show_toast(&title, &message, toast::ToastSeverity::Info);
                }
                if config.audio_alert_enabled {
                    audio::play_gentle_chime();
                }
            } else if pct > low_threshold {
                self.last_alerted_level.remove(&device.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatteryDeviceConfig, BatterySource, DeviceType};

    #[test]
    fn test_notification_alert_logic() {
        let mut mgr = NotificationManager::new();
        let config = BatteryConfig {
            low_battery_threshold: 20,
            critical_battery_threshold: 10,
            audio_alert_enabled: false,
            visual_alert_enabled: false,
            ..Default::default()
        };

        let dev = DeviceBattery::new(
            "test_dev_1",
            "Test Headset",
            DeviceType::Headset,
            25,
            false,
            true,
            BatterySource::LogitechHidpp,
        );

        mgr.check_and_notify(std::slice::from_ref(&dev), &config, false);
        assert!(!mgr.last_alerted_level.contains_key("test_dev_1"));

        let mut dev_low = dev.clone();
        dev_low.percentage = 19;
        mgr.check_and_notify(&[dev_low], &config, false);
        assert_eq!(mgr.last_alerted_level.get("test_dev_1"), Some(&19));

        let mut dev_low2 = dev.clone();
        dev_low2.percentage = 18;
        mgr.check_and_notify(&[dev_low2], &config, false);
        assert_eq!(mgr.last_alerted_level.get("test_dev_1"), Some(&19));

        let mut dev_crit = dev;
        dev_crit.percentage = 8;
        mgr.check_and_notify(&[dev_crit], &config, false);
        assert_eq!(mgr.last_alerted_level.get("test_dev_1"), Some(&8));
    }

    #[test]
    fn test_per_device_mute_custom_threshold_and_fullscreen_defer() {
        let mut mgr = NotificationManager::new();
        let mut config = BatteryConfig {
            low_battery_threshold: 20,
            critical_battery_threshold: 10,
            audio_alert_enabled: false,
            visual_alert_enabled: false,
            defer_alerts_in_fullscreen: true,
            ..Default::default()
        };

        config.device_configs.insert(
            "dev_custom".to_string(),
            BatteryDeviceConfig {
                low_threshold: Some(30),
                critical_threshold: Some(15),
                mute_alerts: false,
                custom_name: None,
                hidden: false,
            },
        );
        config.device_configs.insert(
            "dev_muted".to_string(),
            BatteryDeviceConfig {
                mute_alerts: true,
                ..Default::default()
            },
        );

        let dev_custom = DeviceBattery::new(
            "dev_custom",
            "Custom Mouse",
            DeviceType::Mouse,
            28,
            false,
            true,
            BatterySource::RazerHid,
        );
        let dev_muted = DeviceBattery::new(
            "dev_muted",
            "Muted Headset",
            DeviceType::Headset,
            5,
            false,
            true,
            BatterySource::AudioHeadsetHid,
        );

        // Deferred while fullscreen
        mgr.check_and_notify(&[dev_custom.clone(), dev_muted.clone()], &config, true);
        assert!(!mgr.last_alerted_level.contains_key("dev_custom"));

        // Fires once fullscreen exits
        mgr.check_and_notify(&[dev_custom, dev_muted], &config, false);
        assert_eq!(mgr.last_alerted_level.get("dev_custom"), Some(&28));
        assert!(!mgr.last_alerted_level.contains_key("dev_muted"));
    }

    #[test]
    fn test_full_charge_100_alert_transition() {
        let mut mgr = NotificationManager::new();
        let config = BatteryConfig {
            audio_alert_enabled: false,
            visual_alert_enabled: false,
            full_charge_alert_enabled: true,
            ..Default::default()
        };

        let dev_100_boot = DeviceBattery::new(
            "dev_chg",
            "Gaming Mouse",
            DeviceType::Mouse,
            100,
            true,
            true,
            BatterySource::LogitechHidpp,
        );
        mgr.check_and_notify(std::slice::from_ref(&dev_100_boot), &config, false);
        assert!(!mgr.alerted_full_charge.contains("dev_chg"));

        let mut dev_95 = dev_100_boot.clone();
        dev_95.percentage = 95;
        mgr.check_and_notify(&[dev_95], &config, false);
        assert!(mgr.was_charging_below_full.contains("dev_chg"));
        assert!(!mgr.alerted_full_charge.contains("dev_chg"));

        mgr.check_and_notify(std::slice::from_ref(&dev_100_boot), &config, false);
        assert!(mgr.alerted_full_charge.contains("dev_chg"));

        let mut dev_unplugged = dev_100_boot;
        dev_unplugged.is_charging = false;
        mgr.check_and_notify(&[dev_unplugged], &config, false);
        assert!(!mgr.was_charging_below_full.contains("dev_chg"));
        assert!(!mgr.alerted_full_charge.contains("dev_chg"));
    }
}
