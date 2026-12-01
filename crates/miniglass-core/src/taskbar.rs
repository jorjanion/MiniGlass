use std::fs;
use std::path::PathBuf;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, IsWindowVisible, SetWindowPos, ShowWindow, SystemParametersInfoW,
    HWND_BOTTOM, HWND_TOPMOST, SPIF_SENDCHANGE, SPI_SETWORKAREA, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNA,
};

use crate::config::MiniGlassConfig;
use crate::monitors::enumerate_monitors;

fn state_marker_path() -> PathBuf {
    MiniGlassConfig::config_dir().join("taskbar_hidden.state")
}

unsafe extern "system" fn collect_taskbar_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut class_buf = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut class_buf);
    if len > 0 {
        let name = String::from_utf16_lossy(&class_buf[..len as usize]);
        if name == "Shell_TrayWnd" || name == "Shell_SecondaryTrayWnd" {
            let list = &mut *(lparam.0 as *mut Vec<HWND>);
            list.push(hwnd);
        }
    }
    BOOL(1)
}

fn find_all_taskbar_hwnds() -> Vec<HWND> {
    let mut hwnds = Vec::new();
    let ptr = &mut hwnds as *mut Vec<HWND> as isize;
    unsafe {
        let _ = EnumWindows(Some(collect_taskbar_proc), LPARAM(ptr));
    }
    hwnds
}

pub fn is_native_taskbar_visible() -> bool {
    find_all_taskbar_hwnds()
        .into_iter()
        .any(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() })
}

pub fn hide_native_taskbar() {
    let hwnds = find_all_taskbar_hwnds();
    if hwnds.is_empty() {
        return;
    }
    let marker = state_marker_path();
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&marker, "hidden=1\n");

    unsafe {
        for hwnd in hwnds {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
        }
    }
}

/// Re-hides any primary or secondary Windows taskbar that Explorer re-showed
/// after display/work-area updates (e.g. `Shell_SecondaryTrayWnd` on vertical monitors).
pub fn enforce_native_taskbars_hidden() {
    for hwnd in find_all_taskbar_hwnds() {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
                );
            }
        }
    }
}

pub fn restore_native_taskbar() {
    let hwnds = find_all_taskbar_hwnds();
    unsafe {
        for hwnd in hwnds {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
    }
    restore_all_work_areas();
    let _ = fs::remove_file(state_marker_path());
}

/// Called on startup so if a prior process crashed while hiding the taskbar,
/// we recover gracefully before deciding whether to hide again.
pub fn ensure_taskbar_recovered_on_startup(should_be_hidden: bool) {
    let marker = state_marker_path();
    if marker.exists() && !should_be_hidden {
        restore_native_taskbar();
    }
}

/// Sets the desktop work area for a monitor (used when Dock is in ReserveWorkArea mode).
pub fn set_monitor_work_area(rect: RECT) {
    unsafe {
        let mut r = rect;
        let _ = SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut std::ffi::c_void),
            SPIF_SENDCHANGE,
        );
    }
}

/// Restores work areas across all monitors back to full monitor bounds (minus native taskbar if visible).
pub fn restore_all_work_areas() {
    let monitors = enumerate_monitors();
    for m in monitors {
        let r = RECT {
            left: m.x,
            top: m.y,
            right: m.x + m.width,
            bottom: m.y + m.height,
        };
        set_monitor_work_area(r);
    }
}
