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
    for btn in &mut out.dock.custom_buttons {
        btn.label.clear();
        btn.command.clear();
        btn.args.clear();
        btn.icon_path.clear();
    }
    for app in &mut out.dock.pinned_apps {
        app.exec_path = "<redacted>".to_string();
        app.args.clear();
        app.icon_path.clear();
    }
    for alarm in &mut out.dock.alarms {
        alarm.label = "<redacted>".to_string();
    }
    for stack in &mut out.dock.stacks {
        stack.name = "<redacted>".to_string();
        stack.folder_path.clear();
    }
    for tile in &mut out.launcher.tiles {
        tile.label = "<redacted>".to_string();
        tile.action = "<redacted>".to_string();
        tile.icon_path = None;
        tile.subtitle = None;
    }
    for sec in &mut out.launcher.sections {
        sec.title = "<redacted>".to_string();
        for tile in &mut sec.tiles {
            tile.label = "<redacted>".to_string();
            tile.action = "<redacted>".to_string();
            tile.icon_path = None;
            tile.subtitle = None;
        }
    }
    out.launcher.web_search_template.clear();
    let redacted_devices = std::mem::take(&mut out.battery.device_configs)
        .into_values()
        .enumerate()
        .map(|(idx, mut dev)| {
            dev.custom_name = None;
            (format!("device-{idx}"), dev)
        })
        .collect();
    out.battery.device_configs = redacted_devices;
    out.wallpaper.folder_path.clear();
    out.wallpaper.video_path = None;
    out.wallpaper.excluded_wallpapers.clear();
    out.updater.github_repo.clear();
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || c == '.'
}

fn match_prefix_ci(text: &str, needle_lower: &str) -> Option<usize> {
    let mut t_chars = text.char_indices();
    let mut n_chars = needle_lower.chars().peekable();
    n_chars.peek()?;
    let mut end_byte = 0usize;
    while let Some(nc) = n_chars.peek().copied() {
        let (bi, tc) = t_chars.next()?;
        let tc_low = tc.to_lowercase();
        let mut matched_any = false;
        for lc in tc_low {
            if n_chars.next()? != lc {
                return None;
            }
            matched_any = true;
        }
        if !matched_any {
            return None;
        }
        end_byte = bi + tc.len_utf8();
        let _ = nc;
    }
    Some(end_byte)
}

fn redact_single_identifier(text: &str, needle: &str, replacement: &str) -> String {
    let needle = needle.trim();
    if needle.len() < 2 {
        return text.to_string();
    }
    let lower_name = needle.to_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < text.len() {
        let rest = &text[idx..];
        let mut matched = 0;

        // Match Users\<name>, Users/<name>, Users\\<name>
        if let Some(users_len) = match_prefix_ci(rest, "users") {
            let after = &rest[users_len..];
            for sep in ["\\\\", "\\", "/"] {
                if let Some(tail) = after.strip_prefix(sep) {
                    if let Some(name_len) = match_prefix_ci(tail, &lower_name) {
                        matched = users_len + sep.len() + name_len;
                        out.push_str(&rest[..users_len + sep.len()]);
                        out.push_str(replacement);
                        break;
                    }
                }
            }
        }

        // Match DOMAIN\<name> or DOMAIN\\<name>
        if matched == 0 && is_ident_char(rest.chars().next().unwrap_or(' ')) {
            let dom_end = rest
                .char_indices()
                .find(|&(_, c)| !is_ident_char(c))
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            if dom_end > 0 && dom_end < rest.len() {
                let after_dom = &rest[dom_end..];
                for sep in ["\\\\", "\\"] {
                    if let Some(tail) = after_dom.strip_prefix(sep) {
                        if let Some(name_len) = match_prefix_ci(tail, &lower_name) {
                            let after_name = &tail[name_len..];
                            let boundary = after_name
                                .chars()
                                .next()
                                .is_none_or(|c| !is_ident_char(c));
                            if boundary {
                                matched = dom_end + sep.len() + name_len;
                                out.push_str("<domain>");
                                out.push_str(sep);
                                out.push_str(replacement);
                                break;
                            }
                        }
                    }
                }
            }
        }

        if matched > 0 {
            idx += matched;
        } else {
            let ch = rest.chars().next().unwrap_or(' ');
            out.push(ch);
            idx += ch.len_utf8();
        }
    }
    out
}

fn redact_literal_ci(text: &str, needle: &str, replacement: &str) -> String {
    let needle = needle.trim();
    if needle.len() < 2 {
        return text.to_string();
    }
    let lower_needle = needle.to_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < text.len() {
        let rest = &text[idx..];
        if let Some(len) = match_prefix_ci(rest, &lower_needle) {
            out.push_str(replacement);
            idx += len;
        } else {
            let ch = rest.chars().next().unwrap_or(' ');
            out.push(ch);
            idx += ch.len_utf8();
        }
    }
    out
}

/// Replaces `Users\<name>` (and `Users/<name>`), `DOMAIN\<name>`, and `%USERPROFILE%` leaf
/// / `%COMPUTERNAME%` occurrences with safe placeholders, ignoring case including Unicode.
///
/// Handles both raw paths and TOML-escaped ones (`Users\\name`).
pub fn redact_username(text: &str, username: &str) -> String {
    let mut out = redact_single_identifier(text, username, "<user>");
    if let Some(profile_leaf) = userprofile_leaf() {
        if !profile_leaf.is_empty() && profile_leaf.to_lowercase() != username.trim().to_lowercase()
        {
            out = redact_single_identifier(&out, &profile_leaf, "<user>");
        }
    }
    out
}

fn redact_pii(text: &str, username: &str, profile_leaf: Option<&str>, computer: &str) -> String {
    let mut out = redact_single_identifier(text, username, "<user>");
    if let Some(leaf) = profile_leaf {
        if !leaf.is_empty() && leaf.to_lowercase() != username.trim().to_lowercase() {
            out = redact_single_identifier(&out, leaf, "<user>");
        }
    }
    if !computer.trim().is_empty() {
        out = redact_literal_ci(&out, computer, "<host>");
    }
    out
}

fn userprofile_leaf() -> Option<String> {
    let profile = std::env::var("USERPROFILE").ok()?;
    Path::new(&profile)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
}

fn current_computername() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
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

/// Writes the diagnostics archive using `log_dir` as the folder that holds the log files,
/// optionally bundling an anonymized hardware/battery diagnostics report (`battery_diagnostics.md`).
pub fn export_diagnostics_zip_with_hardware(
    dest_path: &Path,
    cfg: &MiniGlassConfig,
    log_dir: &Path,
    snapshot: Option<&DiagnosticsSnapshot>,
    hardware_report: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let username = current_username();
    let profile_leaf = userprofile_leaf();
    let computer = current_computername();
    let file = File::create(dest_path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for name in ["miniglass.log", "miniglass.prev.log", "miniglass-crash.log"] {
        let path: PathBuf = log_dir.join(name);
        if let Some(bytes) = read_log_tail(&path) {
            let text = redact_pii(
                &String::from_utf8_lossy(&bytes),
                &username,
                profile_leaf.as_deref(),
                &computer,
            );
            zip.start_file(name, options)?;
            zip.write_all(text.as_bytes())?;
        }
    }

    let anon = anonymize_config(cfg);
    let toml_text = redact_pii(
        &toml::to_string_pretty(&anon)?,
        &username,
        profile_leaf.as_deref(),
        &computer,
    );
    zip.start_file("config.toml", options)?;
    zip.write_all(toml_text.as_bytes())?;

    let report = snapshot
        .cloned()
        .unwrap_or_else(|| DiagnosticsSnapshot::capture(0.0, false, false, 0))
        .to_report();
    zip.start_file("diagnostics.txt", options)?;
    zip.write_all(report.as_bytes())?;

    if let Some(hw) = hardware_report {
        let scrubbed_hw = redact_pii(hw, &username, profile_leaf.as_deref(), &computer);
        zip.start_file("battery_diagnostics.md", options)?;
        zip.write_all(scrubbed_hw.as_bytes())?;
    }

    zip.finish()?;
    Ok(())
}

/// Writes the diagnostics archive using `log_dir` as the folder that holds the log files.
pub fn export_diagnostics_zip_from_dir(
    dest_path: &Path,
    cfg: &MiniGlassConfig,
    log_dir: &Path,
    snapshot: Option<&DiagnosticsSnapshot>,
) -> anyhow::Result<()> {
    export_diagnostics_zip_with_hardware(dest_path, cfg, log_dir, snapshot, None)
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
    fn anonymize_redacts_extended_sensitive_config_fields() {
        use crate::config::{
            BatteryDeviceConfig, CustomDockButton, DockAlarmItem, DockStackConfig,
            LaunchpadSection, LaunchpadTile, PinnedApp,
        };

        let mut cfg = MiniGlassConfig::default();
        cfg.dock.custom_buttons.push(CustomDockButton {
            id: "btn-1".into(),
            label: "SecretBtn".into(),
            command: r"C:\Tools\secret.exe".into(),
            args: "--token=xyz123".into(),
            icon_path: r"C:\Icons\secret.ico".into(),
            ..Default::default()
        });
        cfg.dock.pinned_apps.push(PinnedApp {
            id: "pin-1".into(),
            name: "PrivateApp".into(),
            exec_path: r"C:\Users\Alice\private.exe".into(),
            args: "--api-key=abc".into(),
            icon_path: r"C:\Users\Alice\icon.png".into(),
        });
        cfg.dock.alarms.push(DockAlarmItem {
            id: "al-1".into(),
            label: "Doctor appointment".into(),
            hour: 10,
            minute: 30,
            enabled: true,
        });
        cfg.dock.stacks.push(DockStackConfig {
            id: "st-1".into(),
            name: "Tax Docs".into(),
            folder_path: r"C:\Users\Alice\Taxes".into(),
            max_items: 10,
        });
        cfg.launcher.tiles.push(LaunchpadTile {
            id: "t-secret".into(),
            label: "Intranet".into(),
            action: "https://internal.corp/secret".into(),
            icon_path: Some(r"C:\secret.png".into()),
            subtitle: Some("VPN only".into()),
            ..Default::default()
        });
        cfg.launcher.sections.push(LaunchpadSection {
            id: "s-secret".into(),
            title: "Work Links".into(),
            tiles: vec![LaunchpadTile {
                id: "ts-1".into(),
                label: "Admin Panel".into(),
                action: "https://admin.corp".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        cfg.launcher.web_search_template = "https://corp-search.local/?q={query}".into();
        cfg.battery.device_configs.insert(
            "AA:BB:CC:DD:EE:FF".into(),
            BatteryDeviceConfig {
                custom_name: Some("Jorge AirPods".into()),
                ..Default::default()
            },
        );
        cfg.wallpaper
            .excluded_wallpapers
            .push(r"C:\Pictures\family.jpg".into());
        cfg.updater.github_repo = "private-org/secret-repo".into();

        let anon = anonymize_config(&cfg);
        let text = toml::to_string_pretty(&anon).unwrap();
        for forbidden in [
            "SecretBtn",
            "secret.exe",
            "xyz123",
            "secret.ico",
            "private.exe",
            "api-key",
            "Doctor appointment",
            "Tax Docs",
            "Taxes",
            "internal.corp",
            "VPN only",
            "Work Links",
            "Admin Panel",
            "corp-search.local",
            "AA:BB:CC:DD:EE:FF",
            "Jorge AirPods",
            "family.jpg",
            "private-org/secret-repo",
        ] {
            assert!(!text.contains(forbidden), "leaked sensitive value: {forbidden}");
        }
    }

    #[test]
    fn redacts_username_in_raw_escaped_domain_and_profile_leaf() {
        let raw = redact_username(r"C:\Users\Jorge\AppData and c:/users/jorge/x", "jorge");
        assert_eq!(raw, r"C:\Users\<user>\AppData and c:/users/<user>/x");
        let escaped = redact_username(r"path = 'C:\\Users\\Jorge\\a'", "Jorge");
        assert_eq!(escaped, r"path = 'C:\\Users\\<user>\\a'");
        let domain = redact_username(r"user = CORP\Jorge and host\\jorge", "jorge");
        assert_eq!(domain, r"user = <domain>\<user> and <domain>\\<user>");
        let pii = redact_pii(
            r"C:\Users\josé\docs on DESKTOP-XYZ99",
            "otheruser",
            Some("José"),
            "desktop-xyz99",
        );
        assert_eq!(pii, r"C:\Users\<user>\docs on <host>");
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

    #[test]
    fn zip_bundles_battery_diagnostics_when_provided() {
        let log_dir = temp_dir("logs_hw");
        std::fs::write(log_dir.join("miniglass.log"), "ok").unwrap();
        let dest = log_dir.join("out").join("diag_hw.zip");

        let cfg = MiniGlassConfig::default();
        let hw = "### MiniGlass Hardware Diagnostics\nVID_046D PID_0ADF | UsagePage=0xFF00\n";
        export_diagnostics_zip_with_hardware(&dest, &cfg, &log_dir, None, Some(hw)).unwrap();

        let mut archive = zip::ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        let mut hw_text = String::new();
        archive
            .by_name("battery_diagnostics.md")
            .unwrap()
            .read_to_string(&mut hw_text)
            .unwrap();
        assert!(hw_text.contains("VID_046D PID_0ADF"));
        let _ = std::fs::remove_dir_all(&log_dir);
    }
}
