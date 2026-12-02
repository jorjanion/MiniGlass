use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    STGM_READ,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_BINARY,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

use crate::config::PinnedApp;

const PINNED_TASKBAR_REL: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";
const TASKBAND_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";

fn find_utf16_ci_offset(haystack_bytes: &[u8], needle: &str) -> Option<usize> {
    if haystack_bytes.len() < 2 || needle.is_empty() {
        return None;
    }
    let needle_u16: Vec<u16> = needle.to_ascii_lowercase().encode_utf16().collect();
    if needle_u16.is_empty() || haystack_bytes.len() < needle_u16.len() * 2 {
        return None;
    }
    let words: Vec<u16> = haystack_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            let w = u16::from_le_bytes([c[0], c[1]]);
            if (b'A' as u16..=b'Z' as u16).contains(&w) {
                w + 32
            } else {
                w
            }
        })
        .collect();
    words
        .windows(needle_u16.len())
        .position(|win| win == needle_u16.as_slice())
        .map(|idx| idx * 2)
}

fn sort_lnk_paths_by_taskband_order(paths: &mut [PathBuf], favorites_blob: &[u8]) {
    paths.sort_by(|a, b| {
        let a_name = a.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let b_name = b.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let a_off = find_utf16_ci_offset(favorites_blob, a_name);
        let b_off = find_utf16_ci_offset(favorites_blob, b_name);
        match (a_off, b_off) {
            (Some(oa), Some(ob)) => oa.cmp(&ob).then_with(|| a_name.to_ascii_lowercase().cmp(&b_name.to_ascii_lowercase())),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a_name.to_ascii_lowercase().cmp(&b_name.to_ascii_lowercase()),
        }
    });
}

fn read_taskband_favorites_blob() -> Vec<u8> {
    let subkey_w: Vec<u16> = TASKBAND_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_w: Vec<u16> = "Favorites\0".encode_utf16().collect();
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return Vec::new();
        }
        let mut reg_type = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        let q1 = RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut size),
        );
        if q1.is_err() || reg_type != REG_BINARY || size == 0 || size > 512 * 1024 {
            let _ = RegCloseKey(hkey);
            return Vec::new();
        }
        let mut buf = vec![0u8; size as usize];
        let q2 = RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if q2.is_ok() {
            buf.truncate(size as usize);
            buf
        } else {
            Vec::new()
        }
    }
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

fn expand_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            let mut var = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '%' {
                    closed = true;
                    break;
                }
                var.push(next);
            }
            if closed && !var.is_empty() {
                if let Ok(val) = std::env::var(&var) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(&var);
                    out.push('%');
                }
            } else {
                out.push('%');
                out.push_str(&var);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn resolve_lnk_target(lnk_path: &Path) -> Option<(String, String, bool)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let path_w: Vec<u16> = lnk_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        persist.Load(PCWSTR(path_w.as_ptr()), STGM_READ).ok()?;

        let mut target_buf = [0u16; (MAX_PATH as usize) * 2];
        let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32);
        let target_raw = wide_buf_to_string(&target_buf);
        let target = expand_env_vars(&target_raw);

        let mut args_buf = [0u16; 1024];
        let _ = link.GetArguments(&mut args_buf);
        let args = wide_buf_to_string(&args_buf);

        let mut icon_buf = [0u16; (MAX_PATH as usize) * 2];
        let mut icon_idx = 0i32;
        let _ = link.GetIconLocation(&mut icon_buf, &mut icon_idx);
        let custom_icon = !wide_buf_to_string(&icon_buf).is_empty();

        Some((target, args, custom_icon))
    }
}

fn slug_id(name: &str, seen_ids: &mut HashSet<String>) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let stem = if base.is_empty() {
        "pinned-app".to_string()
    } else {
        base
    };
    if seen_ids.insert(stem.clone()) {
        return stem;
    }
    for n in 2..=999 {
        let cand = format!("{stem}-{n}");
        if seen_ids.insert(cand.clone()) {
            return cand;
        }
    }
    format!("{stem}-extra")
}

/// Imports pinned Windows 11 taskbar shortcuts from `%APPDATA%\...\User Pinned\TaskBar`.
pub fn import_windows_pinned_taskbar_apps() -> Vec<PinnedApp> {
    let Ok(appdata) = std::env::var("APPDATA") else {
        return Vec::new();
    };
    let dir = PathBuf::from(appdata).join(PINNED_TASKBAR_REL);
    import_pinned_from_dir(&dir, &read_taskband_favorites_blob())
}

fn import_pinned_from_dir(dir: &Path, favorites_blob: &[u8]) -> Vec<PinnedApp> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut lnk_paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        })
        .collect();

    if lnk_paths.is_empty() {
        return Vec::new();
    }

    sort_lnk_paths_by_taskband_order(&mut lnk_paths, favorites_blob);

    let mut out = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    for lnk in lnk_paths {
        let stem = lnk
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if stem.is_empty() {
            continue;
        }
        let lnk_str = lnk.to_string_lossy().into_owned();
        let resolved = resolve_lnk_target(&lnk);

        let (exec_path, args, icon_path) = match resolved {
            Some((target, args, has_custom_icon)) => {
                let lower_name = stem.to_ascii_lowercase();
                let lower_target = target.to_ascii_lowercase();
                if lower_name == "file explorer"
                    || lower_name == "explorador de archivos"
                    || (target.is_empty() && lower_name.contains("explorer"))
                    || lower_target.ends_with("\\explorer.exe")
                {
                    ("explorer.exe".to_string(), String::new(), String::new())
                } else if !target.is_empty() && Path::new(&target).exists() {
                    let ipath = if has_custom_icon || !args.is_empty() {
                        lnk_str.clone()
                    } else {
                        String::new()
                    };
                    (target, args, ipath)
                } else {
                    (lnk_str.clone(), String::new(), lnk_str)
                }
            }
            None => (lnk_str.clone(), String::new(), lnk_str),
        };

        let dedup_key = (
            exec_path.to_ascii_lowercase(),
            args.to_ascii_lowercase(),
        );
        if !seen_keys.insert(dedup_key) {
            continue;
        }

        let id = slug_id(&stem, &mut seen_ids);
        out.push(PinnedApp {
            id,
            name: stem,
            exec_path,
            args,
            icon_path,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskband_utf16_order_sorts_pinned_shortcuts_and_falls_back_alphabetically() {
        let mut blob = Vec::new();
        for s in ["prefix", "Discord.lnk", "middle", "Brave.lnk", "tail"] {
            for u in s.encode_utf16() {
                blob.extend_from_slice(&u.to_le_bytes());
            }
        }
        let mut paths = vec![
            PathBuf::from(r"C:\TaskBar\Spotify.lnk"),
            PathBuf::from(r"C:\TaskBar\Brave.lnk"),
            PathBuf::from(r"C:\TaskBar\Antigravity.lnk"),
            PathBuf::from(r"C:\TaskBar\Discord.lnk"),
        ];
        sort_lnk_paths_by_taskband_order(&mut paths, &blob);
        let ordered: Vec<String> = paths
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            ordered,
            vec!["Discord.lnk", "Brave.lnk", "Antigravity.lnk", "Spotify.lnk"]
        );
    }

    #[test]
    fn slug_id_deduplicates_cleanly() {
        let mut seen = HashSet::new();
        assert_eq!(slug_id("File Explorer", &mut seen), "file-explorer");
        assert_eq!(slug_id("File Explorer", &mut seen), "file-explorer-2");
        assert_eq!(slug_id("IntelliJ IDEA 2026.1.2", &mut seen), "intellij-idea-2026-1-2");
    }
}
