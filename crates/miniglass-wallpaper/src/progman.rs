use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetAncestor, GetClassNameW, GetDesktopWindow,
    IsWindow, SendMessageTimeoutW, SetParent, ShowWindow, SystemParametersInfoW, GA_PARENT,
    SMTO_NORMAL, SPIF_SENDCHANGE, SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SW_HIDE, SW_SHOWNA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

unsafe fn find_existing_workerw(progman: HWND) -> Option<HWND> {
    let mut workerw = HWND::default();
    let ptr = &mut workerw as *mut HWND as isize;
    let _ = EnumWindows(Some(find_workerw_proc), LPARAM(ptr));

    if !workerw.0.is_null() && IsWindow(workerw).as_bool() {
        return Some(workerw);
    }

    // Windows 11 24H2+: WorkerW may be a direct child of Progman behind SHELLDLL_DefView.
    let mut child = HWND::default();
    while let Ok(next) = FindWindowExW(progman, child, w!("WorkerW"), None) {
        if next.0.is_null() {
            break;
        }
        let defview = FindWindowExW(next, HWND::default(), w!("SHELLDLL_DefView"), None)
            .unwrap_or_default();
        if defview.0.is_null() && IsWindow(next).as_bool() {
            return Some(next);
        }
        child = next;
    }

    None
}

/// Spawns and locates the desktop `WorkerW` layer behind desktop icons
/// (compatible with Windows 10 and Windows 11 24H2+).
pub fn find_desktop_workerw() -> Option<HWND> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).ok()?;
        if progman.0.is_null() {
            return None;
        }
        if let Some(existing) = find_existing_workerw(progman) {
            return Some(existing);
        }

        let mut res = 0usize;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0xD),
            LPARAM(0x1),
            SMTO_NORMAL,
            1000,
            Some(&mut res),
        );

        if let Some(spawned) = find_existing_workerw(progman) {
            return Some(spawned);
        }

        Some(progman)
    }
}

unsafe extern "system" fn find_workerw_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let defview = FindWindowExW(hwnd, HWND::default(), w!("SHELLDLL_DefView"), None)
        .unwrap_or_default();
    if !defview.0.is_null() {
        if let Ok(next_worker) = FindWindowExW(HWND::default(), hwnd, w!("WorkerW"), None) {
            if !next_worker.0.is_null() {
                let out = &mut *(lparam.0 as *mut HWND);
                *out = next_worker;
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

unsafe fn is_desktop_layer_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() {
        return false;
    }
    let mut buf = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut buf);
    if len <= 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len as usize]);
    cls == "WorkerW" || cls == "Progman"
}

/// Returns `true` if `hwnd` is already parented to a valid `WorkerW` or `Progman` desktop layer.
pub fn is_attached_to_desktop_layer(hwnd: HWND) -> bool {
    unsafe {
        let parent = GetAncestor(hwnd, GA_PARENT);
        let desktop = GetDesktopWindow();
        !parent.0.is_null() && parent != desktop && is_desktop_layer_window(parent)
    }
}

/// Attaches `hwnd` to the desktop wallpaper `WorkerW`/`Progman` layer behind desktop icons.
pub fn attach_to_desktop_layer(hwnd: HWND) -> bool {
    if let Some(workerw) = find_desktop_workerw() {
        unsafe {
            let _ = SetParent(hwnd, workerw);
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
        true
    } else {
        false
    }
}

/// Ensures `hwnd` is attached to the desktop layer; returns `true` only if it had to re-attach.
pub fn ensure_desktop_layer_attached(hwnd: HWND) -> bool {
    if is_attached_to_desktop_layer(hwnd) {
        return false;
    }
    attach_to_desktop_layer(hwnd)
}

/// Safely hides and detaches `hwnd` from `WorkerW`/`Progman` back to the desktop root.
pub fn detach_from_desktop_layer(hwnd: HWND) {
    unsafe {
        if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() {
            return;
        }
        let _ = ShowWindow(hwnd, SW_HIDE);
        let parent = GetAncestor(hwnd, GA_PARENT);
        let desktop = GetDesktopWindow();
        if !parent.0.is_null() && parent != desktop {
            let _ = SetParent(hwnd, HWND::default());
        }
    }
}

/// Flushes DWM and requests Windows Explorer to repaint the desktop wallpaper layer
/// after wallpaper surfaces are detached (prevents black screen on Windows 10 exit).
pub fn refresh_desktop_after_detach() {
    unsafe {
        let _ = DwmFlush();
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if !progman.0.is_null() {
                let _ = RedrawWindow(
                    progman,
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
                );
                if let Some(workerw) = find_existing_workerw(progman) {
                    let _ = RedrawWindow(
                        workerw,
                        None,
                        None,
                        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
                    );
                }
            }
        }

        let mut buf = [0u16; 520];
        let got = SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok();
        if got {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            if end > 0 {
                let raw = String::from_utf16_lossy(&buf[..end]);
                if std::path::Path::new(&raw).is_file() {
                    // Explicitly omit SPIF_UPDATEINIFILE so user wallpaper/slideshow settings stay untouched.
                    let _ = SystemParametersInfoW(
                        SPI_SETDESKWALLPAPER,
                        0,
                        Some(buf.as_mut_ptr() as *mut _),
                        SPIF_SENDCHANGE,
                    );
                }
            }
        }

        let _ = RedrawWindow(
            HWND::default(),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
    }
}
