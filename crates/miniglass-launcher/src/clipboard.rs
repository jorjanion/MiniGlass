use miniglass_core::MiniGlassConfig;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::frecency::now_unix_secs;

pub const DEFAULT_CLIPBOARD_MAX_ITEMS: usize = 30;
const PREVIEW_MAX_CHARS: usize = 88;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub text: String,
    pub preview: String,
    pub copied_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardHistory {
    #[serde(default)]
    entries: Vec<ClipboardItem>,
    #[serde(default = "default_max_items")]
    max_items: usize,
}

fn default_max_items() -> usize {
    DEFAULT_CLIPBOARD_MAX_ITEMS
}

impl Default for ClipboardHistory {
    fn default() -> Self {
        Self::new(DEFAULT_CLIPBOARD_MAX_ITEMS)
    }
}

impl ClipboardHistory {
    pub fn new(max_items: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_items: max_items.max(1),
        }
    }

    pub fn default_path() -> PathBuf {
        MiniGlassConfig::config_dir().join("clipboard_history.json")
    }

    pub fn load_default(max_items: usize) -> Self {
        Self::load_from_path(&Self::default_path(), max_items)
    }

    pub fn load_from_path(path: &Path, max_items: usize) -> Self {
        let cap = max_items.max(1);
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::new(cap);
        };
        let mut hist: Self = serde_json::from_str(&raw).unwrap_or_else(|_| Self::new(cap));
        hist.max_items = cap;
        hist.entries.truncate(cap);
        for item in &mut hist.entries {
            if item.preview.is_empty() {
                item.preview = make_preview(&item.text, PREVIEW_MAX_CHARS);
            }
        }
        hist
    }

    pub fn save_default(&self) {
        if let Err(err) = self.save_to_path(&Self::default_path()) {
            tracing::warn!(?err, "failed to persist clipboard history");
        }
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, body)
    }

    pub fn set_max_items(&mut self, max_items: usize) {
        self.max_items = max_items.max(1);
        self.entries.truncate(self.max_items);
    }

    pub fn max_items(&self) -> usize {
        self.max_items
    }

    pub fn push(&mut self, text: String) {
        self.push_at(text, now_unix_secs());
    }

    pub fn push_at(&mut self, text: String, now_unix: u64) {
        if text.trim().is_empty() {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.text == text) {
            self.entries.remove(pos);
        }
        let preview = make_preview(&text, PREVIEW_MAX_CHARS);
        self.entries.insert(
            0,
            ClipboardItem {
                text,
                preview,
                copied_unix: now_unix,
            },
        );
        self.entries.truncate(self.max_items.max(1));
    }

    pub fn entries(&self) -> &[ClipboardItem] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn search(&self, filter: &str) -> Vec<(usize, &ClipboardItem)> {
        let needle = filter.trim().to_lowercase();
        if needle.is_empty() {
            return self.entries.iter().enumerate().collect();
        }
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.preview.to_lowercase().contains(&needle)
                    || item.text.to_lowercase().contains(&needle)
            })
            .collect()
    }
}

pub fn make_preview(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

pub fn format_relative_time(copied_unix: u64, now_unix: u64) -> String {
    let diff = now_unix.saturating_sub(copied_unix);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_deduplicates_orders_newest_first_and_truncates() {
        let mut hist = ClipboardHistory::new(3);
        hist.push_at("   ".into(), 100);
        assert!(hist.is_empty());

        hist.push_at("first item".into(), 100);
        hist.push_at("second\n\tmultiline   item".into(), 200);
        hist.push_at("third item".into(), 300);
        assert_eq!(hist.len(), 3);
        assert_eq!(hist.entries()[0].text, "third item");
        assert_eq!(hist.entries()[1].preview, "second multiline item");

        // Deduplicating moves existing text back to top with fresh timestamp
        hist.push_at("first item".into(), 400);
        assert_eq!(hist.len(), 3);
        assert_eq!(hist.entries()[0].text, "first item");
        assert_eq!(hist.entries()[0].copied_unix, 400);

        // Exceeding max_items drops the oldest
        hist.push_at("fourth item".into(), 500);
        assert_eq!(hist.len(), 3);
        assert!(hist.entries().iter().all(|e| e.text != "second\n\tmultiline   item"));

        let matches = hist.search("FOURTH");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].0, 0);
    }

    #[test]
    fn clipboard_preview_truncates_long_text_and_persists_only_when_saved() {
        let long = "a".repeat(120);
        let preview = make_preview(&long, 20);
        assert_eq!(preview, format!("{}...", "a".repeat(20)));

        let dir = std::env::temp_dir().join(format!(
            "miniglass_clipboard_test_{}",
            std::process::id()
        ));
        let path = dir.join("clipboard_history.json");
        let _ = fs::remove_dir_all(&dir);

        let mut hist = ClipboardHistory::new(10);
        hist.push_at("hello world".into(), 1_700_000_000);
        // Not saved yet -> file does not exist
        assert!(!path.exists());

        hist.save_to_path(&path).expect("save clipboard");
        assert!(path.exists());

        let loaded = ClipboardHistory::load_from_path(&path, 10);
        assert_eq!(loaded, hist);

        let _ = fs::remove_dir_all(&dir);
    }
}
