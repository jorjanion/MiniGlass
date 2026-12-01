use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, SendMessageTimeoutW, SetParent, ShowWindow,
    SMTO_NORMAL, SW_SHOWNA,
};

/// Spawns/locates the desktop WorkerW layer behind desktop icons (Windows 10 & 11 24H2+ compatible).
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

        if !workerw.0.is_null() {
            return Some(workerw);
        }

        // Windows 11 24H2 fallback: WorkerW may be a direct child of Progman
        if let Ok(child_w) = FindWindowExW(progman, HWND::default(), w!("WorkerW"), None) {
            if !child_w.0.is_null() {
                return Some(child_w);
            }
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
