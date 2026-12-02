use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetParent, IsWindow, SendMessageTimeoutW, SetParent,
    ShowWindow, SMTO_NORMAL, SW_SHOWNA,
};

/// Spawns and locates the desktop `WorkerW` layer behind desktop icons
/// (compatible with Windows 10 and Windows 11 24H2+).
pub fn find_desktop_workerw() -> Option<HWND> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).ok()?;
        if progman.0.is_null() {
            return None;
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

/// Returns `true` if `hwnd` currently has a valid desktop parent window, re-attaching if needed.
pub fn ensure_desktop_layer_attached(hwnd: HWND) -> bool {
    unsafe {
        if let Ok(parent) = GetParent(hwnd) {
            if !parent.0.is_null() && IsWindow(parent).as_bool() {
                return true;
            }
        }
    }
    attach_to_desktop_layer(hwnd)
}
