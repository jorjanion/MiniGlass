use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, OnceLock};
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowRect,
    IsWindowVisible, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, GWL_EXSTYLE, HWND_BOTTOM, HWND_TOPMOST, LWA_ALPHA, SPIF_SENDCHANGE,
    SPI_SETWORKAREA, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WS_EX_LAYERED,
};

use crate::config::MiniGlassConfig;
use crate::monitors::{enumerate_monitors, MonitorInfo};

struct WorkAreaBatch {
    rects: Vec<RECT>,
    rehide_taskbar: bool,
}

static WORKAREA_TX: OnceLock<mpsc::Sender<WorkAreaBatch>> = OnceLock::new();
static ORIGINAL_APPBAR_STATE: Mutex<Option<u32>> = Mutex::new(None);
static ORIGINAL_EX_STYLES: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();

fn original_ex_styles() -> &'static Mutex<HashMap<isize, isize>> {
    ORIGINAL_EX_STYLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rects_equal(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn current_work_area_for_target(target: RECT) -> Option<RECT> {
    unsafe {
        let hmon = MonitorFromRect(&target, MONITOR_DEFAULTTONEAREST);
        if hmon.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            Some(mi.rcWork)
        } else {
            None
        }
    }
}

fn filter_changed_work_areas(rects: &[RECT]) -> Vec<RECT> {
    rects
        .iter()
        .copied()
        .filter(|target| {
            current_work_area_for_target(*target)
                .map(|cur| !rects_equal(cur, *target))
                .unwrap_or(true)
        })
        .collect()
}

fn apply_work_areas_deduped(rects: &[RECT]) -> usize {
    let changed = filter_changed_work_areas(rects);
    let len = changed.len();
    for (idx, mut r) in changed.into_iter().enumerate() {
        let flags = if idx + 1 == len {
            SPIF_SENDCHANGE
        } else {
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut r as *mut RECT as *mut std::ffi::c_void),
                flags,
            );
        }
    }
    len
}

fn work_area_sender() -> &'static mpsc::Sender<WorkAreaBatch> {
    WORKAREA_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<WorkAreaBatch>();
        let _ = std::thread::Builder::new()
            .name("miniglass-workarea".into())
            .spawn(move || {
                while let Ok(mut batch) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        batch = newer;
                    }
                    if batch.rehide_taskbar {
                        enforce_native_taskbars_hidden();
                    }
                    let updated = apply_work_areas_deduped(&batch.rects);
                    if (batch.rehide_taskbar && (updated > 0 || is_native_taskbar_visible()))
                        || updated > 0
                    {
                        if batch.rehide_taskbar {
                            enforce_native_taskbars_hidden();
                        }
                        for delay_ms in [50u64, 180, 450] {
                            std::thread::sleep(Duration::from_millis(delay_ms));
                            if batch.rehide_taskbar {
                                enforce_native_taskbars_hidden();
                            }
                            let _ = apply_work_areas_deduped(&batch.rects);
                        }
                    }
                }
            });
        tx
    })
}

/// Reads the live OS work area (`rcWork`) for `monitor` when a valid `HMONITOR` handle
/// is present, falling back to `monitor.work_*` in headless test fixtures.
pub fn current_work_area_for_monitor(monitor: &MonitorInfo) -> RECT {
    if monitor.hmonitor_raw != 0 {
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let hmon = HMONITOR(monitor.hmonitor_raw as *mut std::ffi::c_void);
        if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
            return mi.rcWork;
        }
    }
    RECT {
        left: monitor.work_x,
        top: monitor.work_y,
        right: monitor.work_x + monitor.work_width,
        bottom: monitor.work_y + monitor.work_height,
    }
}

/// Applies monitor work-area updates asynchronously so `SPIF_SENDCHANGE` broadcasts never stall the UI thread.
pub fn apply_monitor_work_areas_async(rects: Vec<RECT>, rehide_taskbar: bool) {
    if rects.is_empty() && !rehide_taskbar {
        return;
    }
    let _ = work_area_sender().send(WorkAreaBatch {
        rects,
        rehide_taskbar,
    });
}

fn state_marker_path() -> PathBuf {
    MiniGlassConfig::config_dir().join("taskbar_hidden.state")
}

fn parse_saved_appbar_state(raw: &str) -> Option<u32> {
    for line in raw.lines() {
        if let Some(rest) = line.trim().strip_prefix("prev_appbar_state=") {
            if let Ok(val) = rest.trim().parse::<u32>() {
                return Some(val);
            }
        }
    }
    None
}

fn read_saved_appbar_state() -> Option<u32> {
    let raw = fs::read_to_string(state_marker_path()).ok()?;
    parse_saved_appbar_state(&raw)
}

fn write_state_marker(prev_appbar_state: Option<u32>) {
    let marker = state_marker_path();
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut content = String::from("hidden=1\n");
    if let Some(state) = prev_appbar_state {
        content.push_str(&format!("prev_appbar_state={state}\n"));
    }
    let _ = fs::write(&marker, content);
}

fn find_all_taskbars() -> Vec<(HWND, bool)> {
    let mut hwnds = Vec::new();
    unsafe {
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !primary.0.is_null() {
                hwnds.push((primary, true));
            }
        }
        let mut prev = HWND::default();
        while let Ok(sec) = FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), None)
        {
            if sec.0.is_null() {
                break;
            }
            hwnds.push((sec, false));
            prev = sec;
        }
    }
    hwnds
}

fn find_primary_taskbar_hwnd() -> Option<HWND> {
    find_all_taskbars()
        .into_iter()
        .find_map(|(hwnd, is_primary)| if is_primary { Some(hwnd) } else { None })
}

fn get_appbar_state(hwnd: HWND) -> u32 {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 }
}

fn set_appbar_state(hwnd: HWND, state: u32) {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

pub fn is_native_taskbar_visible() -> bool {
    find_all_taskbars()
        .into_iter()
        .any(|(hwnd, _)| unsafe { IsWindowVisible(hwnd).as_bool() })
}

unsafe fn cloak_and_hide_taskbar(hwnd: HWND) {
    let key = hwnd.0 as isize;
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    {
        let mut guard = original_ex_styles().lock();
        guard.entry(key).or_insert(ex);
    }
    if (ex & WS_EX_LAYERED.0 as isize) == 0 {
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
    }
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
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

unsafe fn uncloak_taskbar(hwnd: HWND) {
    let key = hwnd.0 as isize;
    let orig_ex = original_ex_styles().lock().remove(&key);
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
    if let Some(ex) = orig_ex {
        let cur_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if cur_ex != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        }
    }
}

pub fn hide_native_taskbar() {
    let hwnds = find_all_taskbars();
    if hwnds.is_empty() {
        return;
    }

    let primary = hwnds
        .iter()
        .find_map(|(hwnd, is_primary)| if *is_primary { Some(*hwnd) } else { None });

    let saved_orig = {
        let mut guard = ORIGINAL_APPBAR_STATE.lock();
        if guard.is_none() {
            let recovered = read_saved_appbar_state().or_else(|| primary.map(get_appbar_state));
            *guard = recovered;
        }
        *guard
    };

    write_state_marker(saved_orig);

    if let Some(primary_hwnd) = primary {
        let cur_state = get_appbar_state(primary_hwnd);
        if (cur_state & ABS_AUTOHIDE) == 0 {
            set_appbar_state(primary_hwnd, cur_state | ABS_AUTOHIDE);
        }
    }

    unsafe {
        for (hwnd, _) in hwnds {
            cloak_and_hide_taskbar(hwnd);
        }
    }
}

/// Re-hides any primary or secondary Windows taskbar that Explorer re-showed
/// while keeping it 0%-alpha cloaked so `SPI_SETWORKAREA` transitions never flash pixels.
pub fn enforce_native_taskbars_hidden() {
    let hwnds = find_all_taskbars();
    for (hwnd, _) in hwnds {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let has_layered = (ex & WS_EX_LAYERED.0 as isize) != 0;
            let mut alpha = 255u8;
            let alpha_nonzero = !has_layered
                || GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), None).is_err()
                || alpha != 0;
            if alpha_nonzero || IsWindowVisible(hwnd).as_bool() {
                cloak_and_hide_taskbar(hwnd);
            }
        }
    }
}

pub fn restore_native_taskbar() {
    let saved_orig = ORIGINAL_APPBAR_STATE
        .lock()
        .take()
        .or_else(read_saved_appbar_state);

    if let Some(primary_hwnd) = find_primary_taskbar_hwnd() {
        let cur_state = get_appbar_state(primary_hwnd);
        let target_state = saved_orig.unwrap_or(cur_state & !ABS_AUTOHIDE);
        if cur_state != target_state {
            set_appbar_state(primary_hwnd, target_state);
        }
    }

    let hwnds = find_all_taskbars();
    let mut taskbar_rects = Vec::new();
    unsafe {
        for (hwnd, _) in hwnds {
            uncloak_taskbar(hwnd);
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
            let mut tr = RECT::default();
            if GetWindowRect(hwnd, &mut tr).is_ok() && tr.right > tr.left && tr.bottom > tr.top {
                taskbar_rects.push(tr);
            }
        }
    }
    restore_work_areas_for_taskbars(&taskbar_rects);
    let _ = fs::remove_file(state_marker_path());
}

fn subtract_taskbar_from_monitor(m: &MonitorInfo, tb: &RECT, work: &mut RECT) {
    let ix_left = m.x.max(tb.left);
    let ix_right = (m.x + m.width).min(tb.right);
    let iy_top = m.y.max(tb.top);
    let iy_bottom = (m.y + m.height).min(tb.bottom);
    if ix_right <= ix_left || iy_bottom <= iy_top {
        return;
    }

    let tb_w = tb.right - tb.left;
    let tb_h = tb.bottom - tb.top;
    if tb_w >= m.width / 2 && (20..=140).contains(&tb_h) {
        if (tb.bottom - (m.y + m.height)).abs() <= 4 {
            work.bottom = work.bottom.min(tb.top);
        } else if (tb.top - m.y).abs() <= 4 {
            work.top = work.top.max(tb.bottom);
        }
    } else if tb_h >= m.height / 2 && (20..=140).contains(&tb_w) {
        if (tb.left - m.x).abs() <= 4 {
            work.left = work.left.max(tb.right);
        } else if (tb.right - (m.x + m.width)).abs() <= 4 {
            work.right = work.right.min(tb.left);
        }
    }
}

fn restore_work_areas_for_taskbars(taskbar_rects: &[RECT]) {
    let monitors = enumerate_monitors();
    let targets: Vec<RECT> = monitors
        .into_iter()
        .map(|m| {
            let mut r = RECT {
                left: m.x,
                top: m.y,
                right: m.x + m.width,
                bottom: m.y + m.height,
            };
            for tb in taskbar_rects {
                subtract_taskbar_from_monitor(&m, tb, &mut r);
            }
            r
        })
        .collect();
    let _ = apply_work_areas_deduped(&targets);
}

/// Called on startup so if a prior process crashed while hiding the taskbar,
/// we recover gracefully before deciding whether to hide again.
pub fn ensure_taskbar_recovered_on_startup(should_be_hidden: bool) {
    let marker = state_marker_path();
    if marker.exists() {
        if let Some(prev) = read_saved_appbar_state() {
            let mut guard = ORIGINAL_APPBAR_STATE.lock();
            if guard.is_none() {
                *guard = Some(prev);
            }
        }
        if !should_be_hidden {
            restore_native_taskbar();
        }
    }
}

/// Sets the desktop work area for a monitor (used when Dock is in ReserveWorkArea mode),
/// skipping `SPI_SETWORKAREA` if the monitor's current `rcWork` already matches.
pub fn set_monitor_work_area(rect: RECT) {
    let _ = apply_work_areas_deduped(&[rect]);
}

/// Restores work areas across all monitors back to full monitor bounds (deduplicated).
pub fn restore_all_work_areas() {
    let monitors = enumerate_monitors();
    let targets: Vec<RECT> = monitors
        .into_iter()
        .map(|m| RECT {
            left: m.x,
            top: m.y,
            right: m.x + m.width,
            bottom: m.y + m.height,
        })
        .collect();
    let _ = apply_work_areas_deduped(&targets);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_appbar_state_round_trips_from_marker_text() {
        let text = "hidden=1\nprev_appbar_state=2\n";
        assert_eq!(parse_saved_appbar_state(text), Some(2));
        assert_eq!(parse_saved_appbar_state("hidden=1\n"), None);
    }

    #[test]
    fn rects_equal_compares_all_edges() {
        let a = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let b = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        assert!(rects_equal(a, a));
        assert!(!rects_equal(a, b));
    }
}
