use std::fs;
use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, IsWindowVisible, ShowWindow, SystemParametersInfoW,
    SPIF_SENDCHANGE, SPI_SETWORKAREA, SW_HIDE, SW_SHOWNA,
};

use crate::config::MiniGlassConfig;
use crate::monitors::enumerate_monitors;

fn state_marker_path() -> PathBuf {
    MiniGlassConfig::config_dir().join("taskbar_hidden.state")
}

fn find_all_taskbar_hwnds() -> Vec<HWND> {
    let mut hwnds = Vec::new();
    unsafe {
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !primary.0.is_null() {
                hwnds.push(primary);
            }
        }
        let mut prev = HWND::default();
        loop {
            match FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), None) {
                Ok(sec) if !sec.0.is_null() => {
                    hwnds.push(sec);
                    prev = sec;
                }
                _ => break,
            }
        }
    }
    hwnds
}

pub fn is_native_taskbar_visible() -> bool {
    unsafe {
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !primary.0.is_null() {
                return IsWindowVisible(primary).as_bool();
            }
        }
    }
    true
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
        }
    }
}

pub fn restore_native_taskbar() {
    let hwnds = find_all_taskbar_hwnds();
    unsafe {
        for hwnd in hwnds {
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
