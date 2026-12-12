//! Runtime diagnostics snapshot and the "export diagnostics" zip bundle.
//!
//! The exported archive never contains personal notes, todos, weather city or the Windows user
//! name: the config is anonymized before it is written, and the user name is scrubbed from the
//! log files.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::config::MiniGlassConfig;

/// Upper bound for each log file stored in the archive (the newest bytes are kept).
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DiagnosticsSnapshot {
    pub fps: f32,
    pub memory_mb: f32,
    pub kbd_hook_active: bool,
    pub mouse_hook_active: bool,
    pub device_lost_recoveries: u32,
    pub version: String,
}

impl Default for DiagnosticsSnapshot {
    fn default() -> Self {
        Self {
            fps: 0.0,
            memory_mb: 0.0,
            kbd_hook_active: false,
            mouse_hook_active: false,
            device_lost_recoveries: 0,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

impl DiagnosticsSnapshot {
    /// Builds a snapshot using the live process memory and the crate version.
    pub fn capture(
        fps: f32,
        kbd_hook_active: bool,
        mouse_hook_active: bool,
        device_lost_recoveries: u32,
    ) -> Self {
        Self {
            fps,
            memory_mb: process_memory_mb(),
            kbd_hook_active,
            mouse_hook_active,
            device_lost_recoveries,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    /// Plain text rendering stored in the archive as `diagnostics.txt`.
    pub fn to_report(&self) -> String {
        format!(
            "MiniGlass {}\nfps: {:.1}\nmemory_mb: {:.1}\nkeyboard_hook_active: {}\nmouse_hook_active: {}\ndevice_lost_recoveries: {}\n",
            self.version,
            self.fps,
            self.memory_mb,
            self.kbd_hook_active,
            self.mouse_hook_active,
            self.device_lost_recoveries
        )
    }
}

/// Working set of the current process in megabytes (`0.0` when the query fails).
pub fn process_memory_mb() -> f32 {
    unsafe {
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .is_ok()
        {
            counters.WorkingSetSize as f32 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

/// Returns a copy of `cfg` without personal data (notes, todos, cities, local paths).
pub fn anonymize_config(cfg: &MiniGlassConfig) -> MiniGlassConfig {
    let mut out = cfg.clone();
    out.widgets.quick_note.clear();
    for todo in &mut out.widgets.todos {
        todo.text = "<redacted>".to_string();
        todo.deadline = None;
    }
    out.dock.weather_city.clear();
    for clock in &mut out.dock.world_clocks {
        clock.city = "<redacted>".to_string();
    }
    out.external_telemetry_url = None;
    out.wallpaper.folder_path.clear();
    out.wallpaper.video_path = None;
    out
}

/// Replaces `Users\<name>` (and `Users/<name>`) with `Users\<user>`, ignoring case.
///
/// Handles both raw paths and TOML-escaped ones (`Users\\name`).
pub fn redact_username(text: &str, username: &str) -> String {
    let username = username.trim();
    if username.len() < 2 {
        return text.to_string();
    }
    let lower_text = text.to_ascii_lowercase();
    let lower_name = username.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < text.len() {
        let rest = &lower_text[idx..];
        let mut matched = 0;
        if let Some(after) = rest.strip_prefix("users") {
            for sep in ["\\\\", "\\", "/"] {
                if let Some(tail) = after.strip_prefix(sep) {
                    if tail.starts_with(&lower_name) {
                        matched = "users".len() + sep.len() + lower_name.len();
                        out.push_str(&text[idx..idx + "users".len() + sep.len()]);
                        out.push_str("<user>");
                        break;
                    }
                }
            }
        }
        if matched > 0 {
            idx += matched;
        } else {
            let ch = text[idx..].chars().next().unwrap_or(' ');
            out.push(ch);
            idx += ch.len_utf8();
        }
    }
    out
}

fn read_log_tail(path: &Path) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > MAX_LOG_BYTES {
        file.seek(SeekFrom::Start(len - MAX_LOG_BYTES)).ok()?;
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn current_username() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// Writes the diagnostics archive using `log_dir` as the folder that holds the log files.
pub fn export_diagnostics_zip_from_dir(
    dest_path: &Path,
    cfg: &MiniGlassConfig,
    log_dir: &Path,
    snapshot: Option<&DiagnosticsSnapshot>,
) -> anyhow::Result<()> {
    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let username = current_username();
    let file = File::create(dest_path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for name in ["miniglass.log", "miniglass.prev.log", "miniglass-crash.log"] {
        let path: PathBuf = log_dir.join(name);
        if let Some(bytes) = read_log_tail(&path) {
            let text = redact_username(&String::from_utf8_lossy(&bytes), &username);
            zip.start_file(name, options)?;
            zip.write_all(text.as_bytes())?;
        }
    }

    let anon = anonymize_config(cfg);
    let toml_text = redact_username(&toml::to_string_pretty(&anon)?, &username);
    zip.start_file("config.toml", options)?;
    zip.write_all(toml_text.as_bytes())?;

    let report = snapshot
        .cloned()
        .unwrap_or_else(|| DiagnosticsSnapshot::capture(0.0, false, false, 0))
        .to_report();
    zip.start_file("diagnostics.txt", options)?;
    zip.write_all(report.as_bytes())?;

    zip.finish()?;
    Ok(())
}

/// Packages the logs (`miniglass.log`, `miniglass.prev.log`, `miniglass-crash.log`) and an
/// anonymized `config.toml` into a zip file at `dest_path`.
pub fn export_diagnostics_zip(dest_path: &Path, cfg: &MiniGlassConfig) -> anyhow::Result<()> {
    export_diagnostics_zip_from_dir(dest_path, cfg, &MiniGlassConfig::config_dir(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("miniglass_diag_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn snapshot_reports_version_and_memory() {
        let snap = DiagnosticsSnapshot::capture(59.5, true, false, 2);
        assert_eq!(snap.version, env!("CARGO_PKG_VERSION"));
        assert!(snap.memory_mb > 0.0);
        assert!(snap.to_report().contains("device_lost_recoveries: 2"));
    }

    #[test]
    fn anonymize_strips_personal_fields() {
        let mut cfg = MiniGlassConfig::default();
        cfg.widgets.quick_note = "my secret note".into();
        cfg.widgets.todos[0].text = "buy a gift".into();
        cfg.dock.weather_city = "Madrid".into();
        let anon = anonymize_config(&cfg);
        assert!(anon.widgets.quick_note.is_empty());
        assert_eq!(anon.widgets.todos[0].text, "<redacted>");
        assert!(anon.dock.weather_city.is_empty());
        let text = toml::to_string_pretty(&anon).unwrap();
        assert!(!text.contains("my secret note"));
        assert!(!text.contains("buy a gift"));
        assert!(!text.contains("Madrid"));
    }

    #[test]
    fn redacts_username_in_raw_and_escaped_paths() {
        let raw = redact_username(r"C:\Users\Jorge\AppData and c:/users/jorge/x", "jorge");
        assert_eq!(raw, r"C:\Users\<user>\AppData and c:/users/<user>/x");
        let escaped = redact_username(r"path = 'C:\\Users\\Jorge\\a'", "Jorge");
        assert_eq!(escaped, r"path = 'C:\\Users\\<user>\\a'");
        assert_eq!(redact_username("nothing here", "jorge"), "nothing here");
        assert_eq!(redact_username("Users/a", "a"), "Users/a");
    }

    #[test]
    fn zip_contains_logs_and_anonymized_config_only() {
        let log_dir = temp_dir("logs");
        std::fs::write(log_dir.join("miniglass.log"), "line one\nline two").unwrap();
        std::fs::write(log_dir.join("miniglass-crash.log"), "panic here").unwrap();
        let dest = log_dir.join("out").join("diag.zip");

        let mut cfg = MiniGlassConfig::default();
        cfg.widgets.quick_note = "private words".into();
        cfg.dock.weather_city = "Springfield".into();
        export_diagnostics_zip_from_dir(&dest, &cfg, &log_dir, None).unwrap();

        let mut archive = zip::ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        let mut names: Vec<String> = archive.file_names().map(str::to_string).collect();
        names.sort();
        assert_eq!(
            names,
            vec!["config.toml", "diagnostics.txt", "miniglass-crash.log", "miniglass.log"]
        );
        let mut config_text = String::new();
        archive
            .by_name("config.toml")
            .unwrap()
            .read_to_string(&mut config_text)
            .unwrap();
        assert!(!config_text.contains("private words"));
        assert!(!config_text.contains("Springfield"));
        let _ = std::fs::remove_dir_all(&log_dir);
    }
}
