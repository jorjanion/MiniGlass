use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct IndexedApp {
    pub name: String,
    pub exec_path: String,
    pub category: String,
}

pub fn index_installed_apps() -> Vec<IndexedApp> {
    let mut apps = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut dirs = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }

    for dir in dirs {
        collect_lnk_recursive(&dir, &mut apps, &mut seen, 0);
    }

    let builtins = [
        ("File Explorer", "explorer.exe"),
        ("Windows Terminal", "wt.exe"),
        ("PowerShell", "powershell.exe"),
        ("Command Prompt", "cmd.exe"),
        ("Notepad", "notepad.exe"),
        ("Calculator", "calc.exe"),
        ("Paint", "mspaint.exe"),
        ("Task Manager", "taskmgr.exe"),
    ];
    for (name, exe) in builtins {
        let key = name.to_ascii_lowercase();
        if seen.insert(key) {
            apps.push(IndexedApp {
                name: name.to_string(),
                exec_path: exe.to_string(),
                category: "System".to_string(),
            });
        }
    }

    apps.sort_by_key(|a| a.name.to_ascii_lowercase());
    apps
}

fn collect_lnk_recursive(
    dir: &Path,
    out: &mut Vec<IndexedApp>,
    seen: &mut std::collections::HashSet<String>,
    depth: usize,
) {
    if depth > 4 || !dir.exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnk_recursive(&path, out, seen, depth + 1);
        } else if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
        {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .trim();
            if stem.is_empty()
                || stem.to_ascii_lowercase().contains("uninstall")
                || stem.to_ascii_lowercase().contains("desinstalar")
            {
                continue;
            }
            let key = stem.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(IndexedApp {
                    name: stem.to_string(),
                    exec_path: path.to_string_lossy().into_owned(),
                    category: "App".to_string(),
                });
            }
        }
    }
}
