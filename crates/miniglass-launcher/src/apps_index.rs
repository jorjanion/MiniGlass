use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, ExtractIconExW, FOLDERID_AppsFolder, IEnumShellItems, IShellItem,
    IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHGetFileInfoW,
    SHGetImageList, SHGetKnownFolderItem, ShellLink, KF_FLAG_DEFAULT, SHFILEINFOW,
    SHGFI_SYSICONINDEX, SHIL_EXTRALARGE, SHIL_JUMBO, SIGDN_DESKTOPABSOLUTEPARSING,
    SIGDN_NORMALDISPLAY, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};

#[derive(Debug, Clone)]
pub struct IndexedApp {
    pub name: String,
    pub exec_path: String,
    pub category: String,
}

#[derive(Debug, Clone)]
pub struct AppIconRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
pub struct AppIconCache {
    rgba: HashMap<String, Option<AppIconRgba>>,
}

impl AppIconCache {
    pub fn get_or_extract(&mut self, target: &str, preferred_size: i32) -> Option<&AppIconRgba> {
        let key = format!("{}@{preferred_size}", target.trim());
        if !self.rgba.contains_key(&key) {
            let extracted = extract_app_icon_rgba(target, preferred_size);
            self.rgba.insert(key.clone(), extracted);
        }
        self.rgba.get(&key).and_then(|v| v.as_ref())
    }
}

pub fn index_installed_apps() -> Vec<IndexedApp> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();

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

    collect_apps_folder_uwp(&mut apps, &mut seen);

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
    seen: &mut HashSet<String>,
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
            if is_ignored_app_name(stem) {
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

fn collect_apps_folder_uwp(out: &mut Vec<IndexedApp>, seen: &mut HashSet<String>) {
    let _com = ComApartmentGuard::init();
    unsafe {
        let Ok(folder): windows::core::Result<IShellItem> =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            return;
        };
        let Ok(enum_items): windows::core::Result<IEnumShellItems> =
            folder.BindToHandler(None, &BHID_EnumItems)
        else {
            return;
        };

        let mut buf: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut buf, Some(&mut fetched)).is_ok() && fetched > 0 {
            if let Some(item) = buf[0].take() {
                let name = item
                    .GetDisplayName(SIGDN_NORMALDISPLAY)
                    .ok()
                    .map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                let name = name.trim();
                if is_ignored_app_name(name) {
                    continue;
                }
                let parsing = item
                    .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)
                    .ok()
                    .map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                let parsing = parsing.trim();
                if parsing.is_empty() {
                    continue;
                }
                let exec_path = if parsing.starts_with("shell:")
                    || parsing.contains(":\\")
                    || parsing.starts_with("\\\\")
                {
                    parsing.to_string()
                } else {
                    format!("shell:AppsFolder\\{parsing}")
                };
                let key = name.to_ascii_lowercase();
                if seen.insert(key) {
                    out.push(IndexedApp {
                        name: name.to_string(),
                        exec_path,
                        category: "App".to_string(),
                    });
                }
            }
        }
    }
}

fn is_ignored_app_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("uninstall") || lower.contains("desinstalar")
}

/// Extracts a clean 32bpp RGBA app icon without any Windows shortcut arrow overlay.
pub fn extract_app_icon_rgba(target: &str, preferred_size: i32) -> Option<AppIconRgba> {
    let cleaned = target.trim().trim_matches('"');
    if cleaned.is_empty()
        || cleaned.starts_with("widget:")
        || cleaned.starts_with("miniglass://")
        || cleaned.starts_with("http://")
        || cleaned.starts_with("https://")
    {
        return None;
    }

    let size = preferred_size.clamp(16, 256);
    let expanded = expand_env_vars(cleaned);
    let lower = expanded.to_ascii_lowercase();

    // 1. Direct raster image file (for custom icon_path)
    if (lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".bmp")
        || lower.ends_with(".webp"))
        && Path::new(&expanded).is_file()
    {
        if let Some(img) = load_raster_image_rgba(&expanded, size as u32) {
            return Some(img);
        }
    }

    let _com = ComApartmentGuard::init();

    // 2. UWP / AppsFolder item
    if lower.starts_with("shell:appsfolder\\") {
        if let Some(img) = extract_shell_item_image(&expanded, size) {
            return Some(img);
        }
    }

    // 3. Windows .lnk shortcut: resolve target + GetIconLocation to avoid shortcut overlay
    if lower.ends_with(".lnk") && Path::new(&expanded).exists() {
        if let Some((icon_loc, icon_idx, lnk_target)) = resolve_lnk_icon_info(&expanded) {
            if !icon_loc.is_empty() {
                if let Some(img) = extract_from_module_or_file(&icon_loc, icon_idx, size) {
                    return Some(img);
                }
            }
            if !lnk_target.is_empty() && !is_zero_byte_app_alias(&lnk_target) {
                if let Some(img) = extract_from_module_or_file(&lnk_target, 0, size) {
                    return Some(img);
                }
                if let Some(img) = extract_sys_imagelist_no_overlay(&lnk_target, size) {
                    return Some(img);
                }
            }
        }
        // Store app .lnk files without a filesystem target still expose a clean base icon via SHGFI_SYSICONINDEX + ILD_TRANSPARENT
        if let Some(img) = extract_sys_imagelist_no_overlay(&expanded, size) {
            return Some(img);
        }
        return None;
    }

    // 4. Internet shortcut (.url): parse IconFile / IconIndex
    if lower.ends_with(".url") && Path::new(&expanded).exists() {
        if let Some((icon_file, icon_idx)) = parse_url_icon_location(&expanded) {
            if let Some(img) = extract_from_module_or_file(&icon_file, icon_idx, size) {
                return Some(img);
            }
        }
        return None;
    }

    // 5. Direct .exe / .dll / .ico or bare command name (e.g. notepad.exe)
    let resolved = resolve_executable_path(&expanded).unwrap_or(expanded);
    if !is_zero_byte_app_alias(&resolved) {
        if let Some(img) = extract_from_module_or_file(&resolved, 0, size) {
            return Some(img);
        }
    }
    if Path::new(&resolved).exists() {
        if let Some(img) = extract_sys_imagelist_no_overlay(&resolved, size) {
            return Some(img);
        }
    }

    None
}

fn load_raster_image_rgba(path: &str, max_size: u32) -> Option<AppIconRgba> {
    let img = image::open(path).ok()?;
    let resized = if img.width() > max_size || img.height() > max_size {
        img.resize_exact(max_size, max_size, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    Some(AppIconRgba {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

fn extract_from_module_or_file(path: &str, icon_index: i32, size: i32) -> Option<AppIconRgba> {
    let expanded = expand_env_vars(path);
    if !Path::new(&expanded).exists() {
        return None;
    }
    let wide: Vec<u16> = expanded.encode_utf16().chain(std::iter::once(0)).collect();
    if wide.len() <= 260 {
        let mut fixed = [0u16; 260];
        fixed[..wide.len()].copy_from_slice(&wide);
        let mut hicons = [HICON::default()];
        let mut icon_id = 0u32;
        unsafe {
            let count = PrivateExtractIconsW(
                &fixed,
                icon_index,
                size,
                size,
                Some(&mut hicons),
                Some(&mut icon_id),
                0,
            );
            if count > 0 && !hicons[0].is_invalid() {
                let res = hicon_to_rgba(hicons[0]);
                let _ = DestroyIcon(hicons[0]);
                if res.is_some() {
                    return res;
                }
            }
        }
    }

    // Fallback: ExtractIconExW
    unsafe {
        let mut large = [HICON::default()];
        let extracted = ExtractIconExW(
            PCWSTR(wide.as_ptr()),
            icon_index,
            Some(large.as_mut_ptr()),
            None,
            1,
        );
        if extracted > 0 && !large[0].is_invalid() {
            let res = hicon_to_rgba(large[0]);
            let _ = DestroyIcon(large[0]);
            if res.is_some() {
                return res;
            }
        }
    }
    None
}

fn extract_sys_imagelist_no_overlay(path: &str, size: i32) -> Option<AppIconRgba> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            Default::default(),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        );
        if ok == 0 {
            return None;
        }
        let list_id = if size > 48 { SHIL_JUMBO } else { SHIL_EXTRALARGE };
        let img_list: IImageList = SHGetImageList(list_id as i32)
            .or_else(|_| SHGetImageList(SHIL_EXTRALARGE as i32))
            .ok()?;
        let hicon = img_list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0).ok()?;
        if hicon.is_invalid() {
            return None;
        }
        let res = hicon_to_rgba(hicon);
        let _ = DestroyIcon(hicon);
        res
    }
}

fn extract_shell_item_image(parsing_path: &str, size: i32) -> Option<AppIconRgba> {
    let wide: Vec<u16> = parsing_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let sz = SIZE { cx: size, cy: size };
        let hbmp = factory
            .GetImage(sz, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
            .or_else(|_| factory.GetImage(sz, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK))
            .ok()?;
        if hbmp.is_invalid() {
            return None;
        }
        let res = hbitmap_to_rgba(hbmp);
        let _ = DeleteObject(hbmp);
        res
    }
}

fn resolve_lnk_icon_info(lnk_path: &str) -> Option<(String, i32, String)> {
    let wide: Vec<u16> = lnk_path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let shell_link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = shell_link.cast().ok()?;
        persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;

        let mut icon_buf = [0u16; 520];
        let mut icon_idx = 0i32;
        let icon_loc = if shell_link
            .GetIconLocation(&mut icon_buf, &mut icon_idx)
            .is_ok()
        {
            expand_env_vars(&utf16_slice_to_string(&icon_buf))
        } else {
            String::new()
        };

        let mut target_buf = [0u16; 520];
        let target = if shell_link
            .GetPath(&mut target_buf, std::ptr::null_mut(), 0)
            .is_ok()
        {
            expand_env_vars(&utf16_slice_to_string(&target_buf))
        } else {
            String::new()
        };

        Some((icon_loc, icon_idx, target))
    }
}

fn parse_url_icon_location(url_path: &str) -> Option<(String, i32)> {
    let text = fs::read_to_string(url_path).ok()?;
    let mut icon_file = None;
    let mut icon_idx = 0i32;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("IconFile=").or_else(|| line.strip_prefix("iconfile=")) {
            let val = expand_env_vars(rest.trim());
            if !val.is_empty() {
                icon_file = Some(val);
            }
        } else if let Some(rest) = line.strip_prefix("IconIndex=").or_else(|| line.strip_prefix("iconindex=")) {
            icon_idx = rest.trim().parse::<i32>().unwrap_or(0);
        }
    }
    icon_file.map(|f| (f, icon_idx))
}

fn resolve_executable_path(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    if Path::new(trimmed).exists() {
        return Some(trimmed.to_string());
    }
    let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 520];
    unsafe {
        let len = SearchPathW(None, PCWSTR(wide.as_ptr()), None, Some(&mut buf), None);
        if len > 0 && (len as usize) < buf.len() {
            return Some(String::from_utf16_lossy(&buf[..len as usize]));
        }
    }
    None
}

fn is_zero_byte_app_alias(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if !lower.contains("\\windowsapps\\") {
        return false;
    }
    fs::metadata(path).map(|m| m.len() == 0).unwrap_or(false)
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty() {
                if let Ok(val) = std::env::var(var_name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(var_name);
                    out.push('%');
                }
            }
            rest = &after[end + 1..];
        } else {
            out.push('%');
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn utf16_slice_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

const MAX_ICON_DIM: u32 = 4096;

fn validated_rgba_byte_len(width: i32, height: i32, is_mono_mask: bool) -> Option<(u32, u32, usize)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let w = width as u32;
    let raw_h = height as u32;
    let h = if is_mono_mask { raw_h / 2 } else { raw_h };
    if h == 0 || w > MAX_ICON_DIM || h > MAX_ICON_DIM {
        return None;
    }
    let byte_len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    Some((w, h, byte_len))
}

fn hicon_to_rgba(hicon: HICON) -> Option<AppIconRgba> {
    if hicon.is_invalid() {
        return None;
    }
    unsafe {
        let mut ii = ICONINFO::default();
        if GetIconInfo(hicon, &mut ii).is_err() {
            return None;
        }
        let is_mono_only = ii.hbmColor.is_invalid();
        let hbm = if !is_mono_only {
            ii.hbmColor
        } else {
            ii.hbmMask
        };
        let res = (|| {
            if hbm.is_invalid() {
                return None;
            }
            let mut bmp = BITMAP::default();
            let got = GetObjectW(
                hbm,
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut _),
            );
            if got <= 0 {
                return None;
            }
            let (w, h, byte_len) =
                validated_rgba_byte_len(bmp.bmWidth, bmp.bmHeight, is_mono_only)?;
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return None;
            }
            let old = SelectObject(hdc, hbm);
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; byte_len];
            let lines = GetDIBits(
                hdc,
                hbm,
                0,
                h,
                Some(bgra.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            );
            let any_alpha = lines > 0 && bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
            let mut mask_bgra = Vec::new();
            if lines > 0 && !any_alpha && !ii.hbmMask.is_invalid() {
                mask_bgra.resize(byte_len, 0);
                let old_m = SelectObject(hdc, ii.hbmMask);
                let _ = GetDIBits(
                    hdc,
                    ii.hbmMask,
                    0,
                    h,
                    Some(mask_bgra.as_mut_ptr() as *mut _),
                    &mut bi,
                    DIB_RGB_COLORS,
                );
                SelectObject(hdc, old_m);
            }
            SelectObject(hdc, old);
            let _ = DeleteDC(hdc);

            if lines <= 0 {
                return None;
            }
            let mut rgba = vec![0u8; byte_len];
            let mut any_visible = false;
            for (idx, (src, dst)) in bgra
                .as_chunks::<4>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
                .enumerate()
            {
                let a = if !any_alpha {
                    if !mask_bgra.is_empty() && mask_bgra[idx * 4] != 0 {
                        0
                    } else {
                        255
                    }
                } else {
                    src[3]
                };
                if a != 0 {
                    any_visible = true;
                }
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = a;
            }
            if any_visible {
                Some(AppIconRgba {
                    width: w,
                    height: h,
                    rgba,
                })
            } else {
                None
            }
        })();

        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask);
        }
        res
    }
}

fn hbitmap_to_rgba(hbmp: HBITMAP) -> Option<AppIconRgba> {
    if hbmp.is_invalid() {
        return None;
    }
    unsafe {
        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            hbmp,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut _),
        );
        if got <= 0 {
            return None;
        }
        let (w, h, byte_len) = validated_rgba_byte_len(bmp.bmWidth, bmp.bmHeight, false)?;
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let old = SelectObject(hdc, hbmp);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; byte_len];
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            h,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(hdc, old);
        let _ = DeleteDC(hdc);
        if lines <= 0 {
            return None;
        }
        let any_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        let mut rgba = vec![0u8; byte_len];
        let mut any_visible = false;
        for (src, dst) in bgra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
        {
            let a = if any_alpha { src[3] } else { 255 };
            if a != 0 {
                any_visible = true;
            }
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = a;
        }
        if any_visible {
            Some(AppIconRgba {
                width: w,
                height: h,
                rgba,
            })
        } else {
            None
        }
    }
}

struct ComApartmentGuard {
    should_uninit: bool,
}

impl ComApartmentGuard {
    fn init() -> Self {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            Self {
                should_uninit: hr.is_ok() && hr != RPC_E_CHANGED_MODE,
            }
        }
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_env_vars_cleanly() {
        let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let out = expand_env_vars(r"%SystemRoot%\System32\notepad.exe");
        assert_eq!(out, format!(r"{win}\System32\notepad.exe"));
    }

    #[test]
    fn extracts_clean_icon_for_builtin_system_exe() {
        let icon = extract_app_icon_rgba("notepad.exe", 64);
        assert!(icon.is_some(), "expected notepad.exe icon to extract cleanly");
        let icon = icon.unwrap();
        assert!(icon.width >= 16 && icon.height >= 16);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }

    #[test]
    fn ignores_urls_and_widgets() {
        assert!(extract_app_icon_rgba("widget:clock_calendar", 64).is_none());
        assert!(extract_app_icon_rgba("miniglass://settings", 64).is_none());
        assert!(extract_app_icon_rgba("https://duckduckgo.com", 64).is_none());
    }

    #[test]
    fn validates_icon_dimensions_and_halves_mono_mask_height() {
        assert_eq!(validated_rgba_byte_len(0, 32, false), None);
        assert_eq!(validated_rgba_byte_len(-16, 32, false), None);
        assert_eq!(validated_rgba_byte_len(4097, 32, false), None);
        assert_eq!(validated_rgba_byte_len(32, 4097, false), None);
        assert_eq!(validated_rgba_byte_len(32, 1, true), None);
        assert_eq!(validated_rgba_byte_len(32, 64, true), Some((32, 32, 32 * 32 * 4)));
        assert_eq!(validated_rgba_byte_len(4096, 4096, false), Some((4096, 4096, 4096 * 4096 * 4)));
    }
}
