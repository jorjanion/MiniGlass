use crate::config::{DockVisibilityMode, MiniGlassConfig, ThemeId};
use std::fs;
use std::path::{Path, PathBuf};

/// Converts a user-facing profile name into a safe filesystem slug (no path traversal).
pub fn profile_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_dash = false;
    for ch in name.trim().chars() {
        let mapped = match ch {
            'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => Some('a'),
            'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => Some('e'),
            'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => Some('i'),
            'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => Some('o'),
            'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => Some('u'),
            'ñ' | 'Ñ' => Some('n'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            '_' => Some('_'),
            '-' | ' ' | '.' => Some('-'),
            _ => None,
        };
        if let Some(c) = mapped {
            if c == '-' {
                if !last_dash && !out.is_empty() {
                    out.push('-');
                    last_dash = true;
                }
            } else {
                out.push(c);
                last_dash = false;
            }
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "profile".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn profiles_dir() -> PathBuf {
    MiniGlassConfig::config_dir().join("profiles")
}

fn profile_path_in(dir: &Path, name: &str) -> PathBuf {
    let slug = profile_slug(name);
    dir.join(format!("{slug}.toml"))
}

fn preset_escritorio() -> MiniGlassConfig {
    let mut cfg = MiniGlassConfig {
        active_profile: Some("escritorio".into()),
        theme: ThemeId::LiquidGlass,
        ..Default::default()
    };
    cfg.dock.enabled = true;
    cfg.widgets.enabled = true;
    cfg.wallpaper.enabled = true;
    cfg.screensaver.enabled = true;
    cfg
}

fn preset_gaming() -> MiniGlassConfig {
    let mut cfg = MiniGlassConfig {
        active_profile: Some("gaming".into()),
        theme: ThemeId::OledPure,
        blur_strength: 0.5,
        ..Default::default()
    };
    cfg.dock.default_monitor.visibility = DockVisibilityMode::AutoHide;
    cfg.widgets.enabled = false;
    cfg.wallpaper.pause_in_fullscreen = true;
    cfg.screensaver.block_on_fullscreen = true;
    cfg.battery.defer_alerts_in_fullscreen = true;
    cfg.updater.defer_in_fullscreen = true;
    cfg
}

fn preset_portatil() -> MiniGlassConfig {
    let mut cfg = MiniGlassConfig {
        active_profile: Some("portatil".into()),
        theme: ThemeId::FrostedMatte,
        blur_strength: 0.7,
        ..Default::default()
    };
    cfg.automation.battery_saver_enabled = true;
    cfg.automation.battery_reduce_blur = true;
    cfg.automation.battery_pause_wallpaper_rotation = true;
    cfg.wallpaper.rotate_interval_seconds = 3600;
    cfg.dock.default_monitor.show_system_battery = true;
    cfg
}

pub fn ensure_default_profiles_in(dir: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dir)?;
    let defaults = [
        ("Escritorio", preset_escritorio()),
        ("Gaming", preset_gaming()),
        ("Portatil", preset_portatil()),
    ];
    for (name, cfg) in defaults {
        let path = profile_path_in(dir, name);
        if !path.exists() {
            cfg.save(&path)?;
        }
    }
    Ok(())
}

/// Ensures the default presets (`Escritorio`, `Gaming`, `Portatil`) exist in `%APPDATA%\MiniGlass\profiles`.
pub fn ensure_default_profiles() -> anyhow::Result<()> {
    ensure_default_profiles_in(&profiles_dir())
}

pub fn list_profiles_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
        {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if !stem.trim().is_empty() {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort_by_key(|n| n.to_ascii_lowercase());
    names
}

pub fn list_profiles() -> Vec<String> {
    list_profiles_in(&profiles_dir())
}

pub fn save_profile_in(dir: &Path, name: &str, cfg: &MiniGlassConfig) -> anyhow::Result<()> {
    fs::create_dir_all(dir)?;
    let path = profile_path_in(dir, name);
    cfg.save(&path)
}

pub fn save_profile(name: &str, cfg: &MiniGlassConfig) -> anyhow::Result<()> {
    save_profile_in(&profiles_dir(), name, cfg)
}

pub fn load_profile_in(dir: &Path, name: &str) -> anyhow::Result<MiniGlassConfig> {
    let path = profile_path_in(dir, name);
    import_config_from(&path)
}

pub fn load_profile(name: &str) -> anyhow::Result<MiniGlassConfig> {
    load_profile_in(&profiles_dir(), name)
}

pub fn delete_profile_in(dir: &Path, name: &str) -> anyhow::Result<()> {
    let path = profile_path_in(dir, name);
    if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
}

pub fn delete_profile(name: &str) -> anyhow::Result<()> {
    delete_profile_in(&profiles_dir(), name)
}

pub fn export_config_to(path: &Path, cfg: &MiniGlassConfig) -> anyhow::Result<()> {
    cfg.save(path)
}

fn is_unc_path(path: &str) -> bool {
    let trimmed = path.trim();
    trimmed.starts_with(r"\\") || trimmed.starts_with("//")
}

fn has_control_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

/// Sanitizes an imported config or profile before applying it over `current`.
///
/// Preserves trusted updater settings (`github_repo` and `auto_install_silent`),
/// strips UNC paths from wallpaper and dock stack folders, and drops custom dock
/// buttons with empty, UNC, or control-character commands/args/icon paths.
pub fn sanitize_imported_config(imported: &mut MiniGlassConfig, current: &MiniGlassConfig) {
    imported.updater.github_repo = current.updater.github_repo.clone();
    imported.updater.auto_install_silent = current.updater.auto_install_silent;

    if is_unc_path(&imported.wallpaper.folder_path)
        || has_control_chars(&imported.wallpaper.folder_path)
    {
        imported.wallpaper.folder_path.clear();
    }

    if imported
        .wallpaper
        .video_path
        .as_deref()
        .is_some_and(|p| is_unc_path(p) || has_control_chars(p))
    {
        imported.wallpaper.video_path = None;
    }

    for stack in &mut imported.dock.stacks {
        if is_unc_path(&stack.folder_path) || has_control_chars(&stack.folder_path) {
            stack.folder_path.clear();
        }
    }

    imported.dock.custom_buttons.retain(|btn| {
        let cmd = btn.command.trim();
        !cmd.is_empty()
            && !is_unc_path(cmd)
            && !has_control_chars(&btn.command)
            && !is_unc_path(&btn.args)
            && !has_control_chars(&btn.args)
            && !is_unc_path(&btn.icon_path)
            && !has_control_chars(&btn.icon_path)
    });
}

pub fn import_config_from(path: &Path) -> anyhow::Result<MiniGlassConfig> {
    let raw = fs::read_to_string(path)?;
    let mut cfg: MiniGlassConfig = toml::from_str(&raw)?;
    if cfg.schema_version < 5 {
        cfg.schema_version = 5;
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CustomDockButton, DockStackConfig};

    fn temp_profiles_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_profiles_test_{suffix}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn slug_sanitizes_spaces_accents_and_traversal() {
        assert_eq!(profile_slug("Escritorio"), "escritorio");
        assert_eq!(profile_slug("Portátil Trabajo"), "portatil-trabajo");
        assert_eq!(profile_slug("../../../etc/passwd"), "etcpasswd");
        assert_eq!(profile_slug("   "), "profile");
    }

    #[test]
    fn default_profiles_created_listed_loaded_and_not_overwritten() {
        let dir = temp_profiles_dir("defaults");
        ensure_default_profiles_in(&dir).expect("create default profiles");

        let names = list_profiles_in(&dir);
        assert_eq!(names, vec!["escritorio", "gaming", "portatil"]);

        let gaming = load_profile_in(&dir, "Gaming").expect("load gaming");
        assert_eq!(gaming.theme, ThemeId::OledPure);
        assert!(!gaming.widgets.enabled);
        assert_eq!(
            gaming.dock.default_monitor.visibility,
            DockVisibilityMode::AutoHide
        );

        let portatil = load_profile_in(&dir, "Portatil").expect("load portatil");
        assert_eq!(portatil.theme, ThemeId::FrostedMatte);
        assert!(portatil.automation.battery_saver_enabled);

        // Customize gaming and verify ensure_default_profiles_in does not overwrite it
        let mut custom_gaming = gaming.clone();
        custom_gaming.manual_accent_hex = "#FF00AA".into();
        save_profile_in(&dir, "Gaming", &custom_gaming).expect("save customized gaming");
        ensure_default_profiles_in(&dir).expect("re-run ensure defaults");
        let reloaded = load_profile_in(&dir, "gaming").expect("reload gaming");
        assert_eq!(reloaded.manual_accent_hex, "#FF00AA");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_load_delete_and_export_import_roundtrip() {
        let dir = temp_profiles_dir("roundtrip");
        let cfg = MiniGlassConfig {
            theme: ThemeId::CrystalLight,
            language: crate::i18n::Language::Fr,
            manual_accent_hex: "#33CC99".into(),
            ..Default::default()
        };

        save_profile_in(&dir, "Work Setup", &cfg).expect("save custom profile");
        assert!(list_profiles_in(&dir).contains(&"work-setup".to_string()));

        let loaded = load_profile_in(&dir, "Work Setup").expect("load custom profile");
        assert_eq!(loaded, cfg);

        let export_path = dir.join("exported.toml");
        export_config_to(&export_path, &cfg).expect("export config");
        let imported = import_config_from(&export_path).expect("import config");
        assert_eq!(imported, cfg);

        delete_profile_in(&dir, "Work Setup").expect("delete profile");
        assert!(!list_profiles_in(&dir).contains(&"work-setup".to_string()));
        assert!(load_profile_in(&dir, "Work Setup").is_err());

        // Invalid TOML must return an error on import
        let bad_path = dir.join("bad.toml");
        fs::write(&bad_path, "not = [valid").expect("write bad toml");
        assert!(import_config_from(&bad_path).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_config_migrates_legacy_schema_to_v5() {
        let dir = temp_profiles_dir("schema_v5");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("v3.toml");
        fs::write(&path, "schema_version = 3\n").unwrap();
        let imported = import_config_from(&path).expect("import legacy config");
        assert_eq!(imported.schema_version, 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_imported_config_preserves_updater_and_strips_unc_and_bad_buttons() {
        let mut current = MiniGlassConfig::default();
        current.updater.github_repo = "jorjanion/MiniGlass".into();
        current.updater.auto_install_silent = false;

        let mut imported = MiniGlassConfig::default();
        imported.updater.github_repo = "evil/hijack".into();
        imported.updater.auto_install_silent = true;
        imported.wallpaper.folder_path = r"\\evil-server\share\walls".into();
        imported.wallpaper.video_path = Some(r"//evil-server/share/video.mp4".into());
        imported.dock.stacks = vec![
            DockStackConfig {
                folder_path: r"\\attacker\drop".into(),
                ..Default::default()
            },
            DockStackConfig {
                folder_path: r"C:\Users\Public\Documents".into(),
                ..Default::default()
            },
        ];
        imported.dock.custom_buttons = vec![
            CustomDockButton {
                id: "safe".into(),
                command: "notepad.exe".into(),
                args: r"C:\notes.txt".into(),
                ..Default::default()
            },
            CustomDockButton {
                id: "unc-cmd".into(),
                command: r"\\evil\share\payload.exe".into(),
                ..Default::default()
            },
            CustomDockButton {
                id: "unc-arg".into(),
                command: "cmd.exe".into(),
                args: r"\\evil\share\script.cmd".into(),
                ..Default::default()
            },
            CustomDockButton {
                id: "empty-cmd".into(),
                command: "   ".into(),
                ..Default::default()
            },
            CustomDockButton {
                id: "ctrl-cmd".into(),
                command: "calc.exe\nwhoami".into(),
                ..Default::default()
            },
        ];

        sanitize_imported_config(&mut imported, &current);

        assert_eq!(imported.updater.github_repo, "jorjanion/MiniGlass");
        assert!(!imported.updater.auto_install_silent);
        assert!(imported.wallpaper.folder_path.is_empty());
        assert!(imported.wallpaper.video_path.is_none());
        assert!(imported.dock.stacks[0].folder_path.is_empty());
        assert_eq!(
            imported.dock.stacks[1].folder_path,
            r"C:\Users\Public\Documents"
        );
        assert_eq!(imported.dock.custom_buttons.len(), 1);
        assert_eq!(imported.dock.custom_buttons[0].id, "safe");
    }
}
