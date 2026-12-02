use std::path::Path;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, MAX_PATH, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    STGM_READ,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    ExtractIconExW, IShellLinkW, SHGetFileInfoW, SHGetImageList, ShellLink, SHFILEINFOW,
    SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHIL_EXTRALARGE, SHIL_JUMBO, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetClassLongPtrW, GetIconInfo, PrivateExtractIconsW, SendMessageTimeoutW,
    GCLP_HICON, GCLP_HICONSM, HICON, ICONINFO, ICON_BIG, ICON_SMALL2, SMTO_ABORTIFHUNG, WM_GETICON,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedShortcut {
    pub target_path: String,
    pub args: String,
    pub icon_location_path: String,
    pub icon_index: i32,
}

pub struct ExtractedIconHandle {
    pub hicon: HICON,
    pub owned: bool,
}

impl Drop for ExtractedIconHandle {
    fn drop(&mut self) {
        if self.owned && !self.hicon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.hicon);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct IconBitmapData {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl IconBitmapData {
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.bgra.len());
        for px in self.bgra.as_chunks::<4>().0 {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(px[3]);
        }
        rgba
    }
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

pub fn expand_env_vars(raw: &str) -> String {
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

pub fn parse_icon_location(spec: &str) -> (&str, i32) {
    let trimmed = spec.trim().trim_matches('"');
    if let Some((path, idx_str)) = trimmed.rsplit_once(',') {
        if let Ok(idx) = idx_str.trim().parse::<i32>() {
            return (path.trim().trim_matches('"'), idx);
        }
    }
    (trimmed, 0)
}

pub fn resolve_shortcut_lnk(lnk_path: &Path) -> Option<ResolvedShortcut> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let path_w: Vec<u16> = lnk_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        persist.Load(PCWSTR(path_w.as_ptr()), STGM_READ).ok()?;

        let mut target_buf = [0u16; (MAX_PATH as usize) * 2];
        let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32);
        let target_path = expand_env_vars(&wide_buf_to_string(&target_buf));

        let mut args_buf = [0u16; 1024];
        let _ = link.GetArguments(&mut args_buf);
        let args = wide_buf_to_string(&args_buf);

        let mut icon_buf = [0u16; (MAX_PATH as usize) * 2];
        let mut icon_index = 0i32;
        let _ = link.GetIconLocation(&mut icon_buf, &mut icon_index);
        let icon_location_path = expand_env_vars(&wide_buf_to_string(&icon_buf));

        Some(ResolvedShortcut {
            target_path,
            args,
            icon_location_path,
            icon_index,
        })
    }
}

pub fn is_zero_byte_app_alias(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\windowsapps\\")
        && std::fs::metadata(path).map(|m| m.len() == 0).unwrap_or(true)
}

pub fn resolve_executable_path(exe_path: &str) -> Option<String> {
    if exe_path.is_empty() || exe_path.contains("://") {
        return None;
    }
    if exe_path.eq_ignore_ascii_case("wt.exe") {
        if let Ok(entries) = std::fs::read_dir(r"C:\Program Files\WindowsApps") {
            for ent in entries.flatten() {
                let name = ent.file_name().to_string_lossy().to_string();
                if name.starts_with("Microsoft.WindowsTerminal_") {
                    let candidate = ent.path().join("WindowsTerminal.exe");
                    if candidate.exists() {
                        return Some(candidate.to_string_lossy().to_string());
                    }
                }
            }
        }
        return None;
    }
    let expanded = expand_env_vars(exe_path);
    if Path::new(&expanded).exists() && !is_zero_byte_app_alias(&expanded) {
        return Some(expanded);
    }
    let wide: Vec<u16> = expanded.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 512];
    let len = unsafe { SearchPathW(None, PCWSTR(wide.as_ptr()), None, Some(&mut buf), None) };
    if len > 0 && (len as usize) < buf.len() {
        let resolved = String::from_utf16_lossy(&buf[..len as usize]);
        if is_zero_byte_app_alias(&resolved) {
            return None;
        }
        Some(resolved)
    } else {
        None
    }
}

pub fn extract_icon_from_resource(
    path: &str,
    icon_index: i32,
    size_px: u32,
) -> Option<ExtractedIconHandle> {
    let expanded = expand_env_vars(path);
    if !Path::new(&expanded).exists() || is_zero_byte_app_alias(&expanded) {
        return None;
    }
    let wide: Vec<u16> = expanded.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if wide.len() <= 260 {
            let mut fixed = [0u16; 260];
            fixed[..wide.len()].copy_from_slice(&wide);
            let mut hicons = [HICON::default()];
            let mut icon_id = 0u32;
            let sz = size_px.clamp(16, 256);
            let extracted = PrivateExtractIconsW(
                &fixed,
                icon_index,
                sz as i32,
                sz as i32,
                Some(&mut hicons),
                Some(&mut icon_id),
                0,
            );
            if extracted > 0 && !hicons[0].is_invalid() {
                return Some(ExtractedIconHandle {
                    hicon: hicons[0],
                    owned: true,
                });
            }
        }

        let mut large = [HICON::default(); 1];
        let count = ExtractIconExW(
            PCWSTR(wide.as_ptr()),
            icon_index,
            Some(large.as_mut_ptr()),
            None,
            1,
        );
        if count > 0 && !large[0].is_invalid() {
            return Some(ExtractedIconHandle {
                hicon: large[0],
                owned: true,
            });
        }
    }
    None
}

/// Extracts an icon from the Windows system image list using `SHGFI_SYSICONINDEX` +
/// `IImageList::GetIcon(..., ILD_TRANSPARENT)` without `SHGFI_LINKOVERLAY` or any overlay mask,
/// ensuring shortcut arrows never appear.
pub fn extract_shell_icon_no_overlay(path: &str, jumbo: bool) -> Option<ExtractedIconHandle> {
    let expanded = expand_env_vars(path);
    let wide: Vec<u16> = expanded.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            Default::default(),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_LARGEICON,
        );
        if res == 0 || sfi.iIcon < 0 {
            return None;
        }
        let list_id = if jumbo { SHIL_JUMBO } else { SHIL_EXTRALARGE };
        let iml: IImageList = SHGetImageList::<IImageList>(list_id as i32)
            .or_else(|_| SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32))
            .ok()?;
        let hicon = iml.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0).ok()?;
        if hicon.is_invalid() {
            None
        } else {
            Some(ExtractedIconHandle { hicon, owned: true })
        }
    }
}

fn extract_from_lnk_clean(lnk_path: &str, size_px: u32) -> Option<ExtractedIconHandle> {
    let p = Path::new(lnk_path);
    if !p.exists() {
        return None;
    }
    if let Some(resolved) = resolve_shortcut_lnk(p) {
        if !resolved.icon_location_path.is_empty() {
            if let Some(ext) =
                extract_icon_from_resource(&resolved.icon_location_path, resolved.icon_index, size_px)
            {
                return Some(ext);
            }
            if Path::new(&resolved.icon_location_path).exists() {
                if let Some(ext) =
                    extract_shell_icon_no_overlay(&resolved.icon_location_path, size_px >= 64)
                {
                    return Some(ext);
                }
            }
        }
        if !resolved.target_path.is_empty() && !is_zero_byte_app_alias(&resolved.target_path) {
            if let Some(ext) = extract_icon_from_resource(&resolved.target_path, 0, size_px) {
                return Some(ext);
            }
            if Path::new(&resolved.target_path).exists() {
                if let Some(ext) =
                    extract_shell_icon_no_overlay(&resolved.target_path, size_px >= 64)
                {
                    return Some(ext);
                }
            }
        }
    }
    extract_shell_icon_no_overlay(lnk_path, size_px >= 64)
}

fn extract_from_spec_clean(spec: &str, size_px: u32) -> Option<ExtractedIconHandle> {
    let (raw_path, idx) = parse_icon_location(spec);
    if raw_path.is_empty() {
        return None;
    }
    if raw_path.to_ascii_lowercase().ends_with(".lnk") {
        return extract_from_lnk_clean(raw_path, size_px);
    }
    if let Some(ext) = extract_icon_from_resource(raw_path, idx, size_px) {
        return Some(ext);
    }
    if Path::new(raw_path).exists() {
        return extract_shell_icon_no_overlay(raw_path, size_px >= 64);
    }
    None
}

/// Extracts a clean `HICON` for a running window, `.lnk` shortcut, `.ico`/`.dll`/`.exe` resource,
/// or executable name with zero shortcut arrow overlay.
pub fn extract_clean_hicon(
    hwnd_raw: isize,
    exec_path: &str,
    icon_path: &str,
    size_px: u32,
) -> Option<ExtractedIconHandle> {
    unsafe {
        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut _);
            let mut res = 0usize;
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut res),
            );
            if res != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(res as *mut _),
                    owned: false,
                });
            }
            let ch = GetClassLongPtrW(hwnd, GCLP_HICON);
            if ch != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(ch as *mut _),
                    owned: false,
                });
            }
        }

        if !icon_path.is_empty() {
            if let Some(ext) = extract_from_spec_clean(icon_path, size_px) {
                return Some(ext);
            }
        }

        if exec_path.to_ascii_lowercase().ends_with(".lnk") {
            if let Some(ext) = extract_from_lnk_clean(exec_path, size_px) {
                return Some(ext);
            }
        }

        if let Some(resolved) = resolve_executable_path(exec_path) {
            if let Some(ext) = extract_icon_from_resource(&resolved, 0, size_px) {
                return Some(ext);
            }
            if let Some(ext) = extract_shell_icon_no_overlay(&resolved, size_px >= 64) {
                return Some(ext);
            }
        }

        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut _);
            let mut res = 0usize;
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(ICON_SMALL2 as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut res),
            );
            if res != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(res as *mut _),
                    owned: false,
                });
            }
            let chs = GetClassLongPtrW(hwnd, GCLP_HICONSM);
            if chs != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(chs as *mut _),
                    owned: false,
                });
            }
        }
    }
    None
}

pub fn hicon_to_bgra(hicon: HICON) -> Option<IconBitmapData> {
    if hicon.is_invalid() {
        return None;
    }
    unsafe {
        let mut ii = ICONINFO::default();
        if GetIconInfo(hicon, &mut ii).is_err() {
            return None;
        }
        let hbm = if !ii.hbmColor.is_invalid() {
            ii.hbmColor
        } else {
            ii.hbmMask
        };
        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            hbm,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut _),
        );
        let result = if got > 0 && bmp.bmWidth > 0 && bmp.bmHeight > 0 {
            let w = bmp.bmWidth as u32;
            let h = bmp.bmHeight as u32;
            let hdc = CreateCompatibleDC(None);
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
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let lines = GetDIBits(
                hdc,
                hbm,
                0,
                h,
                Some(bgra.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            );
            SelectObject(hdc, old);

            if lines > 0 {
                let has_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
                if !has_alpha && !ii.hbmMask.is_invalid() {
                    let old_m = SelectObject(hdc, ii.hbmMask);
                    let mut mask_bgra = vec![0u8; (w * h * 4) as usize];
                    let m_lines = GetDIBits(
                        hdc,
                        ii.hbmMask,
                        0,
                        h,
                        Some(mask_bgra.as_mut_ptr() as *mut _),
                        &mut bi,
                        DIB_RGB_COLORS,
                    );
                    SelectObject(hdc, old_m);
                    if m_lines > 0 {
                        for (dst, msk) in bgra
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(mask_bgra.as_chunks::<4>().0.iter())
                        {
                            dst[3] = if msk[0] > 127 { 0 } else { 255 };
                        }
                    } else {
                        for dst in bgra.as_chunks_mut::<4>().0 {
                            dst[3] = 255;
                        }
                    }
                }
                let _ = DeleteDC(hdc);
                Some(IconBitmapData {
                    width: w,
                    height: h,
                    bgra,
                })
            } else {
                let _ = DeleteDC(hdc);
                None
            }
        } else {
            None
        };
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask);
        }
        result
    }
}

pub fn extract_clean_icon_bgra(
    hwnd_raw: isize,
    exec_path: &str,
    icon_path: &str,
    size_px: u32,
) -> Option<IconBitmapData> {
    let handle = extract_clean_hicon(hwnd_raw, exec_path, icon_path, size_px)?;
    hicon_to_bgra(handle.hicon)
}

pub fn extract_clean_icon_rgba(
    hwnd_raw: isize,
    exec_path: &str,
    icon_path: &str,
    size_px: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let data = extract_clean_icon_bgra(hwnd_raw, exec_path, icon_path, size_px)?;
    Some((data.width, data.height, data.to_rgba()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_icon_location_handles_indices_and_quotes() {
        assert_eq!(
            parse_icon_location(r#""C:\Windows\System32\shell32.dll",-45"#),
            (r"C:\Windows\System32\shell32.dll", -45)
        );
        assert_eq!(
            parse_icon_location(r"C:\Apps\My,App\app.exe,2"),
            (r"C:\Apps\My,App\app.exe", 2)
        );
        assert_eq!(
            parse_icon_location(r"C:\Apps\My,App\app.ico"),
            (r"C:\Apps\My,App\app.ico", 0)
        );
    }

    #[test]
    fn extract_clean_icon_from_system_exe_succeeds() {
        let sys_exe = r"C:\Windows\explorer.exe";
        if Path::new(sys_exe).exists() {
            let bmp = extract_clean_icon_bgra(0, sys_exe, "", 64)
                .expect("explorer.exe should yield a 32bpp icon");
            assert!(bmp.width >= 32 && bmp.height >= 32);
            assert_eq!(bmp.bgra.len(), (bmp.width * bmp.height * 4) as usize);
        }
    }
}
