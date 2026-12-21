use miniglass_core::{atomic_write_file, MiniGlassConfig};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::frecency::now_unix_secs;

pub const DEFAULT_CLIPBOARD_MAX_ITEMS: usize = 30;
pub const MAX_CLIPBOARD_ENTRY_BYTES: usize = 64 * 1024;
const PREVIEW_MAX_CHARS: usize = 88;
#[cfg(windows)]
const DPAPI_MAGIC: &[u8] = b"MGLDPAPI1\n";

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
        let Ok(raw_bytes) = fs::read(path) else {
            return Self::new(cap);
        };

        let (json_bytes, needs_migration) = match decode_persisted_bytes(&raw_bytes) {
            Some(pair) => pair,
            None => {
                tracing::warn!(path = %path.display(), "failed to decrypt clipboard history");
                return Self::new(cap);
            }
        };

        let Ok(raw_str) = std::str::from_utf8(&json_bytes) else {
            return Self::new(cap);
        };
        let Ok(mut hist) = serde_json::from_str::<Self>(raw_str) else {
            return Self::new(cap);
        };

        hist.max_items = cap;
        hist.entries.truncate(cap);
        for item in &mut hist.entries {
            truncate_entry_in_place(&mut item.text, MAX_CLIPBOARD_ENTRY_BYTES);
            if item.preview.is_empty() {
                item.preview = make_preview(&item.text, PREVIEW_MAX_CHARS);
            }
        }
        if needs_migration {
            if let Err(err) = hist.save_to_path(path) {
                tracing::warn!(?err, "failed to migrate plaintext clipboard history to DPAPI");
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
        let body = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let encoded = encode_persisted_bytes(&body)?;
        atomic_write_file(path, &encoded).map_err(std::io::Error::other)
    }

    pub fn delete_default() {
        Self::delete_from_path(&Self::default_path());
    }

    pub fn delete_from_path(path: &Path) {
        if let Err(err) = fs::remove_file(path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(?err, path = %path.display(), "failed to delete clipboard history");
            }
        }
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

    pub fn push_at(&mut self, mut text: String, now_unix: u64) {
        if text.trim().is_empty() {
            return;
        }
        truncate_entry_in_place(&mut text, MAX_CLIPBOARD_ENTRY_BYTES);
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

    pub fn clear_and_delete(&mut self, path: &Path) {
        self.entries.clear();
        Self::delete_from_path(path);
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

fn truncate_entry_in_place(text: &mut String, max_bytes: usize) {
    if text.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

#[cfg(windows)]
fn encode_persisted_bytes(plaintext: &[u8]) -> std::io::Result<Vec<u8>> {
    let protected = dpapi::protect(plaintext)?;
    let mut out = Vec::with_capacity(DPAPI_MAGIC.len() + protected.len());
    out.extend_from_slice(DPAPI_MAGIC);
    out.extend_from_slice(&protected);
    Ok(out)
}

#[cfg(not(windows))]
fn encode_persisted_bytes(plaintext: &[u8]) -> std::io::Result<Vec<u8>> {
    Ok(plaintext.to_vec())
}

#[cfg(windows)]
fn decode_persisted_bytes(raw: &[u8]) -> Option<(Vec<u8>, bool)> {
    if let Some(ciphertext) = raw.strip_prefix(DPAPI_MAGIC) {
        let plain = dpapi::unprotect(ciphertext).ok()?;
        Some((plain, false))
    } else {
        // Legacy plaintext JSON file: signal caller to migrate to DPAPI on disk.
        Some((raw.to_vec(), true))
    }
}

#[cfg(not(windows))]
fn decode_persisted_bytes(raw: &[u8]) -> Option<(Vec<u8>, bool)> {
    Some((raw.to_vec(), false))
}

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
        let len = u32::try_from(data.len()).map_err(|_| io::Error::other("data too large"))?;
        let input = DataBlob {
            cb_data: len,
            pb_data: data.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return Err(io::Error::last_os_error());
        }
        let out = unsafe {
            let slice = std::slice::from_raw_parts(output.pb_data, output.cb_data as usize);
            let vec = slice.to_vec();
            LocalFree(output.pb_data.cast());
            vec
        };
        Ok(out)
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
        let len = u32::try_from(data.len()).map_err(|_| io::Error::other("data too large"))?;
        let input = DataBlob {
            cb_data: len,
            pb_data: data.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return Err(io::Error::last_os_error());
        }
        let out = unsafe {
            let slice = std::slice::from_raw_parts(output.pb_data, output.cb_data as usize);
            let vec = slice.to_vec();
            ptr::write_bytes(output.pb_data, 0, output.cb_data as usize);
            LocalFree(output.pb_data.cast());
            vec
        };
        Ok(out)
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

    #[test]
    fn clipboard_caps_entry_size_encrypts_with_dpapi_and_deletes() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_clipboard_dpapi_test_{}",
            std::process::id()
        ));
        let path = dir.join("clipboard_history.json");
        let _ = fs::remove_dir_all(&dir);

        let mut hist = ClipboardHistory::new(5);
        // Oversized ASCII string capped at 64 KB
        hist.push_at("a".repeat(MAX_CLIPBOARD_ENTRY_BYTES + 4096), 100);
        assert_eq!(hist.entries()[0].text.len(), MAX_CLIPBOARD_ENTRY_BYTES);

        // Oversized multi-byte UTF-8 string capped cleanly on char boundary
        let emoji_blob = "🚀".repeat((MAX_CLIPBOARD_ENTRY_BYTES / 4) + 100);
        hist.push_at(emoji_blob, 200);
        assert!(hist.entries()[0].text.len() <= MAX_CLIPBOARD_ENTRY_BYTES);
        assert_eq!(hist.entries()[0].text.len() % 4, 0);

        let secret = "super-secret-token-12345";
        hist.push_at(secret.into(), 300);
        hist.save_to_path(&path).expect("dpapi save");

        let raw_disk = fs::read(&path).expect("read raw file");
        #[cfg(windows)]
        {
            assert!(raw_disk.starts_with(DPAPI_MAGIC));
            assert!(
                !raw_disk.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "plaintext secret must not appear on disk"
            );
        }

        let loaded = ClipboardHistory::load_from_path(&path, 5);
        assert_eq!(loaded, hist);

        // Legacy plaintext JSON migrates to DPAPI on load
        let legacy_path = dir.join("legacy.json");
        let legacy_json = serde_json::to_vec(&hist).expect("serialize legacy");
        fs::write(&legacy_path, &legacy_json).expect("write legacy");
        let migrated = ClipboardHistory::load_from_path(&legacy_path, 5);
        assert_eq!(migrated, hist);
        #[cfg(windows)]
        {
            let migrated_raw = fs::read(&legacy_path).expect("read migrated");
            assert!(migrated_raw.starts_with(DPAPI_MAGIC));
        }

        // Delete removes file cleanly (and is idempotent)
        hist.clear_and_delete(&path);
        assert!(hist.is_empty());
        assert!(!path.exists());
        ClipboardHistory::delete_from_path(&path);

        let _ = fs::remove_dir_all(&dir);
    }
}
