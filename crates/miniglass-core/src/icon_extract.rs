use std::path::Path;
use windows::core::{s, w, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, MAX_PATH, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    ExtractIconExW, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName,
    SHGetFileInfoW, SHGetImageList, ShellLink, SHFILEINFOW, SHGFI_LARGEICON, SHGFI_SYSICONINDEX,
    SHIL_EXTRALARGE, SHIL_JUMBO, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SLGP_RAWPATH,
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

/// Extracts the Package/Application User Model ID from a `shell:AppsFolder\<AUMID>` exec path.
pub fn extract_aumid_from_exec_path(exec_path: &str) -> Option<&str> {
    let trimmed = exec_path.trim().trim_matches('"');
    let prefix = "shell:appsfolder\\";
    if let Some(head) = trimmed.get(..prefix.len()) {
        if head.eq_ignore_ascii_case(prefix) {
            let rest = trimmed.get(prefix.len()..)?.trim();
            if !rest.is_empty() {
                return Some(rest);
            }
        }
    }
    None
}

/// Queries the Windows Package / Application User Model ID (`AUMID`) for a running process.
/// Returns `None` for non-packaged Win32 processes.
pub fn query_process_aumid(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    type GetAumidFn = unsafe extern "system" fn(HANDLE, *mut u32, PWSTR) -> u32;
    unsafe {
        let k32 = GetModuleHandleW(w!("kernel32.dll")).ok()?;
        let proc_addr = GetProcAddress(k32, s!("GetApplicationUserModelId"))?;
        let get_aumid: GetAumidFn = std::mem::transmute(proc_addr);

        let proc_h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut len = 256u32;
        let mut buf = vec![0u16; len as usize];
        let mut rc = get_aumid(proc_h, &mut len, PWSTR(buf.as_mut_ptr()));
        if rc == 122 && len > 0 && len <= 1024 {
            buf.resize(len as usize, 0);
            rc = get_aumid(proc_h, &mut len, PWSTR(buf.as_mut_ptr()));
        }
        let _ = CloseHandle(proc_h);
        if rc != 0 {
            return None;
        }
        let s = wide_buf_to_string(&buf);
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// Converts an `HBITMAP` (such as from `IShellItemImageFactory::GetImage`) into straight 32bpp BGRA.
pub fn hbitmap_to_bgra(hbm: HBITMAP) -> Option<IconBitmapData> {
    if hbm.is_invalid() {
        return None;
    }
    unsafe {
        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            hbm,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut _),
        );
        if got <= 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
            return None;
        }
        let w = bmp.bmWidth as u32;
        let h = bmp.bmHeight as u32;
        if w > 1024 || h > 1024 {
            return None;
        }
        let buf_len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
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
        let mut bgra = vec![0u8; buf_len];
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
        let _ = DeleteDC(hdc);
        if lines == 0 {
            return None;
        }
        if !bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
            for px in bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        Some(IconBitmapData {
            width: w,
            height: h,
            bgra,
        })
    }
}

/// Extracts a Microsoft Store / UWP app icon directly via `shell:AppsFolder\<AUMID>`
/// using `IShellItemImageFactory` without touching restricted `WindowsApps` exe binaries.
pub fn extract_store_app_icon_bgra(aumid: &str, size_px: u32) -> Option<IconBitmapData> {
    let trimmed = aumid.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsing_name = format!("shell:AppsFolder\\{trimmed}");
    let wide: Vec<u16> = parsing_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let sz = size_px.clamp(16, 256) as i32;
    unsafe {
        let _com = crate::win32_safe::ComGuard::apartment();
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let hbm = factory
            .GetImage(SIZE { cx: sz, cy: sz }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
            .or_else(|_| factory.GetImage(SIZE { cx: sz, cy: sz }, SIIGBF_BIGGERSIZEOK))
            .ok()?;
        let data = hbitmap_to_bgra(hbm);
        let _ = DeleteObject(hbm);
        data
    }
}

pub fn resolve_shortcut_lnk(lnk_path: &Path) -> Option<ResolvedShortcut> {
    unsafe {
        let _com = crate::win32_safe::ComGuard::apartment();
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
/// Local/in-kernel sources are checked before any cross-process `WM_GETICON` message so
/// WinUI3/UWP or hung windows never stall the UI thread.
pub fn extract_clean_hicon(
    hwnd_raw: isize,
    exec_path: &str,
    icon_path: &str,
    size_px: u32,
) -> Option<ExtractedIconHandle> {
    unsafe {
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
            let ch = GetClassLongPtrW(hwnd, GCLP_HICON);
            if ch != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(ch as *mut _),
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

            let mut res = 0usize;
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                12,
                Some(&mut res),
            );
            if res != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(res as *mut _),
                    owned: false,
                });
            }

            let mut res_sm = 0usize;
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(ICON_SMALL2 as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                12,
                Some(&mut res_sm),
            );
            if res_sm != 0 {
                return Some(ExtractedIconHandle {
                    hicon: HICON(res_sm as *mut _),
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
        let is_mono = ii.hbmColor.is_invalid();
        let hbm = if !is_mono {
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
        let result = (|| -> Option<IconBitmapData> {
            if got <= 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                return None;
            }
            let w = bmp.bmWidth as u32;
            let raw_h = bmp.bmHeight as u32;
            let h = if is_mono && raw_h >= 2 { raw_h / 2 } else { raw_h };
            if w == 0 || h == 0 || w > 1024 || h > 1024 {
                return None;
            }
            let buf_len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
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
            let mut bgra = vec![0u8; buf_len];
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
                    let mut mask_bgra = vec![0u8; buf_len];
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
        })();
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

    #[test]
    fn extract_aumid_from_exec_path_and_non_packaged_process_work() {
        assert_eq!(
            extract_aumid_from_exec_path(
                "shell:AppsFolder\\5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App"
            ),
            Some("5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App")
        );
        assert_eq!(
            extract_aumid_from_exec_path("SHELL:AppsFolder\\MyApp!Id"),
            Some("MyApp!Id")
        );
        assert_eq!(extract_aumid_from_exec_path(r"C:\Windows\explorer.exe"), None);
        // Non-ASCII strings whose byte length crosses the 17-byte prefix boundary mid-codepoint.
        assert_eq!(extract_aumid_from_exec_path("ééééééééé"), None);
        assert_eq!(extract_aumid_from_exec_path("日本語のパス\\app.exe"), None);
        assert_eq!(extract_aumid_from_exec_path("aééééééééé"), None);
        assert_eq!(query_process_aumid(std::process::id()), None);
    }
}
