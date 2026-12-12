use miniglass_core::MiniGlassConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HALF_LIFE_DAYS: f64 = 7.0;
const BOOST_SCALE: f64 = 55.0;
const MAX_BOOST: i32 = 220;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub count: u32,
    pub last_used_unix: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrecencyStore {
    #[serde(default)]
    entries: HashMap<String, FrecencyEntry>,
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn app_frecency_key(exec_path: &str) -> String {
    format!("app:{}", exec_path.trim().to_ascii_lowercase())
}

pub fn cmd_frecency_key(command_id: &str) -> String {
    format!("cmd:{}", command_id.trim().to_ascii_lowercase())
}

impl FrecencyStore {
    pub fn default_path() -> PathBuf {
        MiniGlassConfig::config_dir().join("launcher_frecency.json")
    }

    pub fn load_default() -> Self {
        Self::load_from_path(&Self::default_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_default(&self) {
        if let Err(err) = self.save_to_path(&Self::default_path()) {
            tracing::warn!(?err, "failed to persist launcher frecency store");
        }
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, body)
    }

    pub fn record_use(&mut self, key: &str) {
        self.record_use_at(key, now_unix_secs());
    }

    pub fn record_use_at(&mut self, key: &str, now_unix: u64) {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return;
        }
        let entry = self
            .entries
            .entry(trimmed.to_string())
            .or_insert(FrecencyEntry {
                count: 0,
                last_used_unix: now_unix,
            });
        entry.count = entry.count.saturating_add(1);
        entry.last_used_unix = entry.last_used_unix.max(now_unix);
    }

    pub fn score_boost(&self, key: &str, now_unix: u64) -> i32 {
        let Some(entry) = self.entries.get(key.trim()) else {
            return 0;
        };
        if entry.count == 0 {
            return 0;
        }
        let age_days = now_unix.saturating_sub(entry.last_used_unix) as f64 / 86_400.0;
        let decay = (-age_days * std::f64::consts::LN_2 / HALF_LIFE_DAYS).exp();
        let freq = (1.0 + entry.count as f64).ln();
        ((freq * BOOST_SCALE * decay).round() as i32).clamp(0, MAX_BOOST)
    }

    pub fn get(&self, key: &str) -> Option<&FrecencyEntry> {
        self.entries.get(key.trim())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frecency_boost_grows_with_frequency_and_decays_over_time() {
        let mut store = FrecencyStore::default();
        let t0 = 1_700_000_000u64;

        assert_eq!(store.score_boost("app:code.exe", t0), 0);

        store.record_use_at("app:code.exe", t0);
        let boost_once = store.score_boost("app:code.exe", t0);
        assert!(boost_once > 0);

        for _ in 0..5 {
            store.record_use_at("app:code.exe", t0);
        }
        let boost_many = store.score_boost("app:code.exe", t0);
        assert!(boost_many > boost_once);

        // After 7 days (one half-life), boost should drop roughly in half.
        let boost_after_week = store.score_boost("app:code.exe", t0 + 7 * 86_400);
        assert!(boost_after_week < boost_many);
        let ratio = boost_after_week as f64 / boost_many as f64;
        assert!(
            (0.45..=0.55).contains(&ratio),
            "expected ~0.5 half-life ratio, got {ratio:.3}"
        );

        // After 60 days, decay should be very small.
        let boost_old = store.score_boost("app:code.exe", t0 + 60 * 86_400);
        assert!(boost_old < boost_after_week);
    }

    #[test]
    fn frecency_persists_roundtrip_to_json() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_frecency_test_{}",
            std::process::id()
        ));
        let path = dir.join("launcher_frecency.json");
        let _ = fs::remove_dir_all(&dir);

        let mut store = FrecencyStore::default();
        store.record_use_at("app:wt.exe", 1_700_000_100);
        store.record_use_at("app:wt.exe", 1_700_000_200);
        store.record_use_at("cmd:settings", 1_700_000_300);
        store.save_to_path(&path).expect("save frecency");

        let loaded = FrecencyStore::load_from_path(&path);
        assert_eq!(loaded, store);
        assert_eq!(loaded.get("app:wt.exe").map(|e| e.count), Some(2));
        assert_eq!(loaded.get("cmd:settings").map(|e| e.count), Some(1));

        let _ = fs::remove_dir_all(&dir);
    }
}
