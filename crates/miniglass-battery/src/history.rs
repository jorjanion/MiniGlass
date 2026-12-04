use crate::{BatteryPoint, DeviceBattery};
use miniglass_core::MiniGlassConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_POINTS_PER_DEVICE: usize = 96;
const MAX_AGE_SECS: u64 = 24 * 3600;
const PERIODIC_SAMPLE_SECS: u64 = 300;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BatteryHistoryStore {
    #[serde(default)]
    pub devices: BTreeMap<String, Vec<BatteryPoint>>,
}

impl BatteryHistoryStore {
    pub fn history_path() -> PathBuf {
        let dir = MiniGlassConfig::config_dir();
        let _ = fs::create_dir_all(&dir);
        dir.join("battery_history.toml")
    }

    pub fn load_from_path(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::history_path())
    }

    pub fn save_to_path(&self, path: &Path) {
        if let Ok(content) = toml::to_string(self) {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
            if fs::write(&tmp, &content).is_ok() {
                if path.exists() {
                    let _ = fs::remove_file(path);
                }
                if fs::rename(&tmp, path).is_ok() {
                    return;
                }
                let _ = fs::remove_file(&tmp);
            }
            let _ = fs::write(path, content);
        }
    }

    pub fn save(&self) {
        self.save_to_path(&Self::history_path());
    }

    pub fn now_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// Records current battery readings if a percentage/charging change occurred or >=5m elapsed.
    pub fn record_snapshot(&mut self, devices: &[DeviceBattery], now_secs: u64) -> bool {
        let mut dirty = false;

        for dev in devices {
            if !dev.is_connected {
                continue;
            }
            let entry = self.devices.entry(dev.id.clone()).or_default();
            let pct = dev.percentage.min(100);

            let should_push = match entry.last() {
                None => true,
                Some(last) => {
                    last.percentage != pct
                        || last.is_charging != dev.is_charging
                        || now_secs.saturating_sub(last.timestamp_secs) >= PERIODIC_SAMPLE_SECS
                }
            };

            if should_push {
                entry.push(BatteryPoint {
                    timestamp_secs: now_secs,
                    percentage: pct,
                    is_charging: dev.is_charging,
                });
                dirty = true;
            }

            let cutoff = now_secs.saturating_sub(MAX_AGE_SECS);
            if entry.len() > 1 {
                let before = entry.len();
                let last_pt = entry.last().cloned();
                entry.retain(|p| p.timestamp_secs >= cutoff);
                if entry.is_empty() {
                    if let Some(lp) = last_pt {
                        entry.push(lp);
                    }
                }
                if entry.len() != before {
                    dirty = true;
                }
            }

            if entry.len() > MAX_POINTS_PER_DEVICE {
                let excess = entry.len() - MAX_POINTS_PER_DEVICE;
                entry.drain(0..excess);
                dirty = true;
            }
        }

        dirty
    }

    pub fn points_for(&self, device_id: &str) -> &[BatteryPoint] {
        self.devices
            .get(device_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatterySource, DeviceType};

    #[test]
    fn test_history_record_dedup_pruning_and_roundtrip() {
        let mut store = BatteryHistoryStore::default();
        let dev = DeviceBattery::new(
            "mouse_1",
            "Gaming Mouse",
            DeviceType::Mouse,
            80,
            false,
            true,
            BatterySource::LogitechHidpp,
        );

        let t0 = 1_700_000_000u64;
        assert!(store.record_snapshot(std::slice::from_ref(&dev), t0));
        assert_eq!(store.points_for("mouse_1").len(), 1);

        // Same pct 60s later -> deduplicated
        assert!(!store.record_snapshot(std::slice::from_ref(&dev), t0 + 60));
        assert_eq!(store.points_for("mouse_1").len(), 1);

        // Same pct 301s later -> periodic anchor recorded
        assert!(store.record_snapshot(std::slice::from_ref(&dev), t0 + 301));
        assert_eq!(store.points_for("mouse_1").len(), 2);

        // Percentage change -> recorded immediately
        let mut dev2 = dev;
        dev2.percentage = 78;
        assert!(store.record_snapshot(&[dev2], t0 + 320));
        assert_eq!(store.points_for("mouse_1").len(), 3);

        // Atomic save + reload roundtrip
        let dir = std::env::temp_dir().join(format!("miniglass_hist_test_{}", std::process::id()));
        let path = dir.join("battery_history.toml");
        store.save_to_path(&path);
        let reloaded = BatteryHistoryStore::load_from_path(&path);
        assert_eq!(reloaded, store);
        let _ = fs::remove_dir_all(&dir);
    }
}
