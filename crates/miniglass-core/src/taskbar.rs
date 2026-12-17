use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETSTATE, ABM_NEW,
    ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE, ABN_POSCHANGED, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, FindWindowW,
    GetLayeredWindowAttributes, GetMessageW, GetWindowLongPtrW, GetWindowRect, IsWindow,
    IsWindowVisible, PostMessageW, PostQuitMessage, RegisterClassExW, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    CREATESTRUCTW, GWLP_USERDATA, GWL_EXSTYLE, HWND_BOTTOM, HWND_MESSAGE, HWND_TOPMOST, LWA_ALPHA,
    MSG, SPIF_SENDCHANGE, SPI_SETWORKAREA, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_APP, WM_DESTROY,
    WM_NCCREATE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::{DockPosition, MiniGlassConfig};
use crate::monitors::{enumerate_monitors, MonitorInfo};

struct WorkAreaBatch {
    rects: Vec<RECT>,
    rehide_taskbar: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppBarReservation {
    pub monitor_id: String,
    pub edge: u32,
    pub monitor_rect: RECT,
    pub reserve_px: i32,
    pub work_rect: RECT,
}

pub fn appbar_edge_for_position(pos: DockPosition) -> u32 {
    match pos {
        DockPosition::Left => ABE_LEFT,
        DockPosition::Top => ABE_TOP,
        DockPosition::Right => ABE_RIGHT,
        DockPosition::Bottom => ABE_BOTTOM,
    }
}

/// Computes the thin edge rectangle for a Win32 AppBar inside `monitor_rect`.
pub fn compute_appbar_edge_rect(monitor_rect: RECT, edge: u32, reserve_px: i32) -> RECT {
    let mon_w = (monitor_rect.right - monitor_rect.left).max(2);
    let mon_h = (monitor_rect.bottom - monitor_rect.top).max(2);
    let max_thick = match edge {
        e if e == ABE_LEFT || e == ABE_RIGHT => (mon_w / 2).max(1),
        _ => (mon_h / 2).max(1),
    };
    let thick = reserve_px.clamp(1, max_thick);
    match edge {
        e if e == ABE_LEFT => RECT {
            left: monitor_rect.left,
            top: monitor_rect.top,
            right: monitor_rect.left + thick,
            bottom: monitor_rect.bottom,
        },
        e if e == ABE_TOP => RECT {
            left: monitor_rect.left,
            top: monitor_rect.top,
            right: monitor_rect.right,
            bottom: monitor_rect.top + thick,
        },
        e if e == ABE_RIGHT => RECT {
            left: monitor_rect.right - thick,
            top: monitor_rect.top,
            right: monitor_rect.right,
            bottom: monitor_rect.bottom,
        },
        _ => RECT {
            left: monitor_rect.left,
            top: monitor_rect.bottom - thick,
            right: monitor_rect.right,
            bottom: monitor_rect.bottom,
        },
    }
}

fn adjust_appbar_thickness(mut rc: RECT, edge: u32, reserve_px: i32, monitor_rect: RECT) -> RECT {
    let mon_w = (monitor_rect.right - monitor_rect.left).max(2);
    let mon_h = (monitor_rect.bottom - monitor_rect.top).max(2);
    let max_thick = match edge {
        e if e == ABE_LEFT || e == ABE_RIGHT => (mon_w / 2).max(1),
        _ => (mon_h / 2).max(1),
    };
    let thick = reserve_px.clamp(1, max_thick);
    match edge {
        e if e == ABE_LEFT => {
            rc.right = (rc.left + thick).min(monitor_rect.right);
        }
        e if e == ABE_TOP => {
            rc.bottom = (rc.top + thick).min(monitor_rect.bottom);
        }
        e if e == ABE_RIGHT => {
            rc.left = (rc.right - thick).max(monitor_rect.left);
        }
        _ => {
            rc.top = (rc.bottom - thick).max(monitor_rect.top);
        }
    }
    rc
}

enum AppBarCommand {
    Sync {
        reservations: Vec<AppBarReservation>,
        fallback_work_rects: Vec<RECT>,
        rehide_taskbar: bool,
    },
    RemoveAll,
}

struct AppBarSentinelEntry {
    hwnd_raw: isize,
    reservation: AppBarReservation,
    last_rc: Option<RECT>,
    last_positioned_at: Option<Instant>,
}

struct AppBarThreadState {
    sentinels: HashMap<String, AppBarSentinelEntry>,
}

const WM_APPBAR_CALLBACK: u32 = WM_APP + 0x55;
const WM_APPBAR_COMMAND: u32 = WM_APP + 0x56;

static WORKAREA_TX: OnceLock<mpsc::Sender<WorkAreaBatch>> = OnceLock::new();
static APPBAR_CTRL: OnceLock<(isize, std::sync::Arc<AppBarThreadStateWrapper>)> = OnceLock::new();
static REGISTERED_APPBAR_HWNDS: OnceLock<Mutex<Vec<isize>>> = OnceLock::new();
static ORIGINAL_APPBAR_STATE: Mutex<Option<u32>> = Mutex::new(None);
static ORIGINAL_EX_STYLES: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();

struct AppBarThreadStateWrapper {
    pending: Mutex<Option<AppBarCommand>>,
    inner: Mutex<AppBarThreadState>,
}

fn registered_appbar_hwnds() -> &'static Mutex<Vec<isize>> {
    REGISTERED_APPBAR_HWNDS.get_or_init(|| Mutex::new(Vec::new()))
}

fn original_ex_styles() -> &'static Mutex<HashMap<isize, isize>> {
    ORIGINAL_EX_STYLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rects_equal(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn rect_contained_in(inner: RECT, outer: RECT) -> bool {
    inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

fn active_monitor_matches_rect(monitor_rect: RECT) -> bool {
    unsafe {
        let hmon = MonitorFromRect(&monitor_rect, MONITOR_DEFAULTTONULL);
        if hmon.is_invalid() {
            return false;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(hmon, &mut mi).as_bool() && rects_equal(mi.rcMonitor, monitor_rect)
    }
}

fn current_work_area_for_target(target: RECT) -> Option<RECT> {
    unsafe {
        let hmon = MonitorFromRect(&target, MONITOR_DEFAULTTONULL);
        if hmon.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() && rect_contained_in(target, mi.rcMonitor) {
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
            current_work_area_for_target(*target).is_some_and(|cur| !rects_equal(cur, *target))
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

fn unregister_appbar_hwnd(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
    registered_appbar_hwnds()
        .lock()
        .retain(|&raw| raw != hwnd.0 as isize);
}

fn register_and_position_appbar(entry: &mut AppBarSentinelEntry) {
    if !active_monitor_matches_rect(entry.reservation.monitor_rect) {
        return;
    }
    let hwnd = HWND(entry.hwnd_raw as *mut std::ffi::c_void);
    let desired_edge_rc = compute_appbar_edge_rect(
        entry.reservation.monitor_rect,
        entry.reservation.edge,
        entry.reservation.reserve_px,
    );

    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APPBAR_CALLBACK,
        uEdge: entry.reservation.edge,
        rc: desired_edge_rc,
        ..Default::default()
    };

    unsafe {
        let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    }
    abd.rc = adjust_appbar_thickness(
        abd.rc,
        entry.reservation.edge,
        entry.reservation.reserve_px,
        entry.reservation.monitor_rect,
    );
    unsafe {
        let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);
        let w = (abd.rc.right - abd.rc.left).max(1);
        let h = (abd.rc.bottom - abd.rc.top).max(1);
        let _ = SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            abd.rc.left,
            abd.rc.top,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    entry.last_rc = Some(abd.rc);
    entry.last_positioned_at = Some(Instant::now());
}

fn create_appbar_sentinel_window(monitor_id: &str, state_ptr: isize) -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let cls = w!("MiniGlassAppBarSentinel");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(appbar_sentinel_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let title: Vec<u16> = format!("MiniGlass AppBar {monitor_id}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            cls,
            windows::core::PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinst,
            Some(state_ptr as *const _),
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        Some(hwnd)
    }
}

fn sync_appbar_entries(
    state: &mut AppBarThreadState,
    state_ptr: isize,
    reservations: Vec<AppBarReservation>,
    fallback_work_rects: Vec<RECT>,
    rehide_taskbar: bool,
) {
    if rehide_taskbar {
        enforce_native_taskbars_hidden();
    }

    // Remove sentinels for monitors no longer in ReserveWorkArea mode
    let stale_keys: Vec<String> = state
        .sentinels
        .keys()
        .filter(|id| !reservations.iter().any(|r| &r.monitor_id == *id))
        .cloned()
        .collect();
    for key in stale_keys {
        if let Some(entry) = state.sentinels.remove(&key) {
            let hwnd = HWND(entry.hwnd_raw as *mut std::ffi::c_void);
            unregister_appbar_hwnd(hwnd);
            unsafe {
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    if !fallback_work_rects.is_empty() {
        let _ = apply_work_areas_deduped(&fallback_work_rects);
    }

    let mut unverified_work_rects = Vec::new();
    for res in reservations {
        if let Some(entry) = state.sentinels.get_mut(&res.monitor_id) {
            entry.reservation = res.clone();
            register_and_position_appbar(entry);
        } else if let Some(hwnd) = create_appbar_sentinel_window(&res.monitor_id, state_ptr) {
            let mut abd_new = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                uCallbackMessage: WM_APPBAR_CALLBACK,
                ..Default::default()
            };
            unsafe {
                let _ = SHAppBarMessage(ABM_NEW, &mut abd_new);
            }
            let raw = hwnd.0 as isize;
            registered_appbar_hwnds().lock().push(raw);
            let mut entry = AppBarSentinelEntry {
                hwnd_raw: raw,
                reservation: res.clone(),
                last_rc: None,
                last_positioned_at: None,
            };
            register_and_position_appbar(&mut entry);
            state.sentinels.insert(res.monitor_id.clone(), entry);
        }

        if current_work_area_for_target(res.work_rect)
            .is_some_and(|cur| !rects_equal(cur, res.work_rect))
        {
            unverified_work_rects.push(res.work_rect);
        }
    }

    if !unverified_work_rects.is_empty() {
        let _ = apply_work_areas_deduped(&unverified_work_rects);
    }

    if rehide_taskbar {
        enforce_native_taskbars_hidden();
    }
}

fn remove_all_appbar_entries(state: &mut AppBarThreadState) {
    let entries: Vec<AppBarSentinelEntry> = state.sentinels.drain().map(|(_, v)| v).collect();
    for entry in entries {
        let hwnd = HWND(entry.hwnd_raw as *mut std::ffi::c_void);
        unregister_appbar_hwnd(hwnd);
        unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn appbar_ctrl_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppBarThreadStateWrapper;
    if !ptr.is_null() {
        let wrapper = &*ptr;
        if msg == WM_APPBAR_COMMAND {
            if let Some(cmd) = wrapper.pending.lock().take() {
                if let Some(mut guard) = wrapper.inner.try_lock() {
                    match cmd {
                        AppBarCommand::Sync {
                            reservations,
                            fallback_work_rects,
                            rehide_taskbar,
                        } => {
                            sync_appbar_entries(
                                &mut guard,
                                ptr as isize,
                                reservations,
                                fallback_work_rects,
                                rehide_taskbar,
                            );
                        }
                        AppBarCommand::RemoveAll => {
                            remove_all_appbar_entries(&mut guard);
                        }
                    }
                }
            }
            return LRESULT(0);
        }
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn appbar_sentinel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppBarThreadStateWrapper;
    if !ptr.is_null() && msg == WM_APPBAR_CALLBACK && (wparam.0 as u32) == ABN_POSCHANGED {
        let wrapper = &*ptr;
        if let Some(mut guard) = wrapper.inner.try_lock() {
            let hwnd_raw = hwnd.0 as isize;
            if let Some(entry) = guard
                .sentinels
                .values_mut()
                .find(|e| e.hwnd_raw == hwnd_raw)
            {
                if entry
                    .last_positioned_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
                {
                    return LRESULT(0);
                }
                if !active_monitor_matches_rect(entry.reservation.monitor_rect) {
                    return LRESULT(0);
                }
                let res_work = entry.reservation.work_rect;
                let drifted = current_work_area_for_target(res_work)
                    .is_some_and(|cur| !rects_equal(cur, res_work));
                if drifted {
                    register_and_position_appbar(entry);
                }
            }
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn appbar_controller() -> Option<&'static (isize, std::sync::Arc<AppBarThreadStateWrapper>)> {
    if let Some(ctrl) = APPBAR_CTRL.get() {
        return Some(ctrl);
    }
    let wrapper = std::sync::Arc::new(AppBarThreadStateWrapper {
        pending: Mutex::new(None),
        inner: Mutex::new(AppBarThreadState {
            sentinels: HashMap::new(),
        }),
    });
    let state_for_thread = wrapper.clone();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<isize>(1);
    let spawn_res = std::thread::Builder::new()
        .name("miniglass-appbar".into())
        .spawn(move || unsafe {
            let Ok(hinst) = GetModuleHandleW(None) else {
                let _ = ready_tx.send(0);
                return;
            };
            let cls = w!("MiniGlassAppBarCtrl");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(appbar_ctrl_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
            let state_ptr = std::sync::Arc::as_ptr(&state_for_thread) as isize;
            let ctrl_hwnd = CreateWindowExW(
                Default::default(),
                cls,
                w!("MiniGlassAppBarCtrl"),
                Default::default(),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                hinst,
                Some(state_ptr as *const _),
            )
            .unwrap_or_default();
            let _ = ready_tx.send(ctrl_hwnd.0 as isize);
            if ctrl_hwnd.0.is_null() {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    if spawn_res.is_err() {
        return None;
    }
    let hwnd_raw = ready_rx.recv().unwrap_or(0);
    if hwnd_raw == 0 {
        return None;
    }
    Some(APPBAR_CTRL.get_or_init(|| (hwnd_raw, wrapper)))
}

/// Registers and positions per-monitor Win32 AppBars asynchronously so Windows Explorer
/// and DWM reserve work area across all monitors (including vertical/portrait secondary displays)
/// and immediately resize already-maximized windows without blocking the UI thread.
pub fn sync_reserved_appbars_async(
    reservations: Vec<AppBarReservation>,
    fallback_work_rects: Vec<RECT>,
    rehide_taskbar: bool,
) {
    if !reservations.is_empty() || !registered_appbar_hwnds().lock().is_empty() {
        if let Some((hwnd_raw, wrapper)) = appbar_controller() {
            *wrapper.pending.lock() = Some(AppBarCommand::Sync {
                reservations,
                fallback_work_rects,
                rehide_taskbar,
            });
            unsafe {
                let _ = PostMessageW(
                    HWND(*hwnd_raw as *mut std::ffi::c_void),
                    WM_APPBAR_COMMAND,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            return;
        }
    }
    let mut all_rects: Vec<RECT> = reservations.into_iter().map(|r| r.work_rect).collect();
    all_rects.extend(fallback_work_rects);
    apply_monitor_work_areas_async(all_rects, rehide_taskbar);
}

/// Immediately unregisters every reserved Win32 AppBar (safe to call on shutdown or panic).
pub fn remove_all_reserved_appbars() {
    let raw_hwnds: Vec<isize> = {
        let mut guard = registered_appbar_hwnds().lock();
        guard.drain(..).collect()
    };
    for raw in raw_hwnds {
        let hwnd = HWND(raw as *mut std::ffi::c_void);
        if unsafe { IsWindow(hwnd).as_bool() } {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                ..Default::default()
            };
            unsafe {
                let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
        }
    }
    if let Some((ctrl_raw, wrapper)) = APPBAR_CTRL.get() {
        *wrapper.pending.lock() = Some(AppBarCommand::RemoveAll);
        unsafe {
            let _ = PostMessageW(
                HWND(*ctrl_raw as *mut std::ffi::c_void),
                WM_APPBAR_COMMAND,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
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
    for (hwnd, is_primary) in hwnds {
        if is_primary {
            let cur_state = get_appbar_state(hwnd);
            if (cur_state & ABS_AUTOHIDE) == 0 {
                set_appbar_state(hwnd, cur_state | ABS_AUTOHIDE);
            }
        }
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
    remove_all_reserved_appbars();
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
    remove_all_reserved_appbars();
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

    #[test]
    fn appbar_edge_rect_handles_landscape_and_portrait_monitors() {
        let primary = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        assert_eq!(
            compute_appbar_edge_rect(primary, ABE_BOTTOM, 72),
            RECT {
                left: 0,
                top: 1368,
                right: 2560,
                bottom: 1440,
            }
        );
        assert_eq!(
            compute_appbar_edge_rect(primary, ABE_TOP, 64),
            RECT {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 64,
            }
        );

        let portrait_sec = RECT {
            left: -1080,
            top: 0,
            right: 0,
            bottom: 1920,
        };
        assert_eq!(
            compute_appbar_edge_rect(portrait_sec, ABE_BOTTOM, 72),
            RECT {
                left: -1080,
                top: 1848,
                right: 0,
                bottom: 1920,
            }
        );
        assert_eq!(
            compute_appbar_edge_rect(portrait_sec, ABE_LEFT, 72),
            RECT {
                left: -1080,
                top: 0,
                right: -1008,
                bottom: 1920,
            }
        );
        assert_eq!(
            compute_appbar_edge_rect(portrait_sec, ABE_RIGHT, 72),
            RECT {
                left: -72,
                top: 0,
                right: 0,
                bottom: 1920,
            }
        );
    }

    #[test]
    fn rect_contained_in_checks_monitor_bounds() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let work = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1368,
        };
        let other_mon = RECT {
            left: 2560,
            top: 0,
            right: 5120,
            bottom: 1368,
        };
        assert!(rect_contained_in(work, mon));
        assert!(rect_contained_in(mon, mon));
        assert!(!rect_contained_in(other_mon, mon));
    }
}
