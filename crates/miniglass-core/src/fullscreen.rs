use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowLongW,
    GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, GWL_STYLE,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_CAPTION, WS_DLGFRAME, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_THICKFRAME,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullscreenState {
    Normal,
    D3dFullscreen,
    PresentationOrBusy,
    BorderlessFullscreenWindow,
}

impl FullscreenState {
    pub fn is_fullscreen(self) -> bool {
        !matches!(self, Self::Normal)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullscreenReport {
    pub state: FullscreenState,
    pub monitor_hmon: Option<isize>,
    pub fullscreen_monitors: Vec<isize>,
}

impl Default for FullscreenReport {
    fn default() -> Self {
        Self {
            state: FullscreenState::Normal,
            monitor_hmon: None,
            fullscreen_monitors: Vec::new(),
        }
    }
}

impl FullscreenReport {
    pub fn is_any_fullscreen(&self) -> bool {
        self.state.is_fullscreen()
    }

    pub fn is_fullscreen_on_monitor(&self, hmonitor_raw: isize) -> bool {
        if hmonitor_raw != 0 && self.fullscreen_monitors.contains(&hmonitor_raw) {
            return true;
        }
        if !self.state.is_fullscreen() {
            return false;
        }
        match self.monitor_hmon {
            Some(mon) => hmonitor_raw != 0 && mon == hmonitor_raw,
            None => matches!(self.state, FullscreenState::D3dFullscreen),
        }
    }
}

/// Returns `true` only when a window's style indicates a genuine borderless/exclusive
/// fullscreen window rather than a normal maximized application window.
pub fn is_borderless_fullscreen_style(style: u32, is_zoomed: bool) -> bool {
    if (style & WS_CAPTION.0) == WS_CAPTION.0 {
        return false;
    }
    if (style & WS_THICKFRAME.0) != 0 {
        return false;
    }
    if is_zoomed && (style & (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_DLGFRAME.0)) != 0 {
        return false;
    }
    true
}

unsafe fn window_class_name(hwnd: HWND) -> String {
    let mut class_buf = [0u16; 128];
    let len = GetClassNameW(hwnd, &mut class_buf).clamp(0, class_buf.len() as i32) as usize;
    String::from_utf16_lossy(&class_buf[..len])
}

fn is_ignored_shell_or_overlay_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
    ) || class_name.starts_with("MiniGlass")
}

unsafe fn query_window_bounds(hwnd: HWND) -> Option<RECT> {
    let mut ext_rect = RECT::default();
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut ext_rect as *mut RECT as *mut std::ffi::c_void,
        std::mem::size_of::<RECT>() as u32,
    );
    if hr.is_ok() && ext_rect.right > ext_rect.left && ext_rect.bottom > ext_rect.top {
        return Some(ext_rect);
    }
    let mut win_rect = RECT::default();
    if GetWindowRect(hwnd, &mut win_rect).is_ok() {
        Some(win_rect)
    } else {
        None
    }
}

fn rect_covers_monitor(win_rect: RECT, mr: RECT) -> bool {
    win_rect.left <= mr.left + 1
        && win_rect.top <= mr.top + 1
        && win_rect.right >= mr.right - 1
        && win_rect.bottom >= mr.bottom - 1
}

#[derive(Debug, Clone, Copy)]
struct WindowCandidate {
    hmon: isize,
    style: u32,
    ex_style: u32,
    is_zoomed: bool,
    covers_monitor: bool,
    width: i32,
    height: i32,
}

fn resolve_unoccluded_fullscreen_monitors(windows_z_order: &[WindowCandidate]) -> Vec<isize> {
    let mut occluded_monitors: Vec<isize> = Vec::new();
    let mut fullscreen_monitors: Vec<isize> = Vec::new();
    for w in windows_z_order {
        if w.hmon == 0 || w.width <= 1 || w.height <= 1 {
            continue;
        }
        if (w.ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)) != 0 {
            continue;
        }
        if fullscreen_monitors.contains(&w.hmon) || occluded_monitors.contains(&w.hmon) {
            continue;
        }
        if is_borderless_fullscreen_style(w.style, w.is_zoomed) && w.covers_monitor {
            fullscreen_monitors.push(w.hmon);
        } else if (w.ex_style & WS_EX_TOPMOST.0) == 0 && w.width >= 120 && w.height >= 80 {
            occluded_monitors.push(w.hmon);
        }
    }
    fullscreen_monitors.sort_unstable();
    fullscreen_monitors.dedup();
    fullscreen_monitors
}

unsafe extern "system" fn collect_window_candidates_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<WindowCandidate>);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }

    let class_name = window_class_name(hwnd);
    if is_ignored_shell_or_overlay_class(&class_name) {
        return BOOL(1);
    }

    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut std::ffi::c_void,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)) != 0 {
        return BOOL(1);
    }
    if (ex_style & WS_EX_LAYERED.0) != 0 {
        let mut alpha = 255u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
            && (flags.0 & LWA_ALPHA.0) != 0
            && alpha == 0
        {
            return BOOL(1);
        }
    }

    let Some(win_rect) = query_window_bounds(hwnd) else {
        return BOOL(1);
    };
    let width = win_rect.right - win_rect.left;
    let height = win_rect.bottom - win_rect.top;
    if width <= 1 || height <= 1 {
        return BOOL(1);
    }

    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    if hmon.is_invalid() {
        return BOOL(1);
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
        return BOOL(1);
    }

    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let is_zoomed = IsZoomed(hwnd).as_bool();
    list.push(WindowCandidate {
        hmon: hmon.0 as isize,
        style,
        ex_style,
        is_zoomed,
        covers_monitor: rect_covers_monitor(win_rect, mi.rcMonitor),
        width,
        height,
    });
    BOOL(1)
}

fn collect_unoccluded_fullscreen_monitors() -> Vec<isize> {
    let mut candidates: Vec<WindowCandidate> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect_window_candidates_proc),
            LPARAM(&mut candidates as *mut Vec<WindowCandidate> as isize),
        );
    }
    resolve_unoccluded_fullscreen_monitors(&candidates)
}

/// Returns `true` when the foreground application window is a normal maximized window with
/// standard frame styles (caption, thickframe, or dialog frame) rather than a borderless or
/// exclusive fullscreen surface.
pub fn is_normal_maximized_window(fg_is_app: bool, style: u32, is_zoomed: bool) -> bool {
    fg_is_app && is_zoomed && !is_borderless_fullscreen_style(style, true)
}

fn classify_fullscreen_state(
    fg_is_app: bool,
    fg_hmon: Option<isize>,
    style: u32,
    is_zoomed: bool,
    quns_is_d3d: bool,
    quns_is_presentation: bool,
    borderless_covers_monitor: bool,
) -> FullscreenReport {
    if is_normal_maximized_window(fg_is_app, style, is_zoomed) {
        return FullscreenReport::default();
    }
    if quns_is_d3d {
        return FullscreenReport {
            state: FullscreenState::D3dFullscreen,
            monitor_hmon: fg_hmon,
            fullscreen_monitors: Vec::new(),
        };
    }
    if quns_is_presentation {
        return FullscreenReport {
            state: FullscreenState::PresentationOrBusy,
            monitor_hmon: fg_hmon,
            fullscreen_monitors: Vec::new(),
        };
    }
    if fg_is_app && is_borderless_fullscreen_style(style, is_zoomed) && borderless_covers_monitor {
        return FullscreenReport {
            state: FullscreenState::BorderlessFullscreenWindow,
            monitor_hmon: fg_hmon,
            fullscreen_monitors: Vec::new(),
        };
    }
    FullscreenReport::default()
}

pub fn query_fullscreen_report() -> FullscreenReport {
    let mut fullscreen_monitors = collect_unoccluded_fullscreen_monitors();
    unsafe {
        let fg = GetForegroundWindow();
        let fg_valid = !fg.0.is_null() && IsWindowVisible(fg).as_bool() && !IsIconic(fg).as_bool();
        let fg_class = if fg_valid {
            window_class_name(fg)
        } else {
            String::new()
        };
        let fg_is_app = fg_valid && !is_ignored_shell_or_overlay_class(&fg_class);
        let fg_hmon = if fg_is_app {
            let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
            if hmon.is_invalid() {
                None
            } else {
                Some(hmon.0 as isize)
            }
        } else {
            None
        };

        let (style, zoomed) = if fg_is_app {
            (
                GetWindowLongW(fg, GWL_STYLE) as u32,
                IsZoomed(fg).as_bool(),
            )
        } else {
            (0, false)
        };

        // Never let transient QUNS_RUNNING_D3D_FULL_SCREEN / presentation states hide the dock
        // while a normal maximized app window is focused during a work-area transition, while
        // preserving unoccluded fullscreen monitors on other displays.
        if is_normal_maximized_window(fg_is_app, style, zoomed) {
            return FullscreenReport {
                state: FullscreenState::Normal,
                monitor_hmon: None,
                fullscreen_monitors,
            };
        }

        let (quns_is_d3d, quns_is_presentation) = match SHQueryUserNotificationState() {
            Ok(state) => (
                state == QUNS_RUNNING_D3D_FULL_SCREEN,
                state == QUNS_PRESENTATION_MODE,
            ),
            Err(_) => (false, false),
        };

        let mut borderless_covers_monitor = false;
        let mut target_hmon = fg_hmon;
        if fg_is_app && !quns_is_d3d && !quns_is_presentation && is_borderless_fullscreen_style(style, zoomed)
        {
            if let Some(win_rect) = query_window_bounds(fg) {
                let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() && rect_covers_monitor(win_rect, mi.rcMonitor) {
                    borderless_covers_monitor = true;
                    target_hmon = Some(hmon.0 as isize);
                }
            }
        }

        let mut report = classify_fullscreen_state(
            fg_is_app,
            target_hmon,
            style,
            zoomed,
            quns_is_d3d,
            quns_is_presentation,
            borderless_covers_monitor,
        );
        if report.state.is_fullscreen() {
            if let Some(mon) = report.monitor_hmon {
                if mon != 0 {
                    fullscreen_monitors.push(mon);
                    fullscreen_monitors.sort_unstable();
                    fullscreen_monitors.dedup();
                }
            }
        }
        report.fullscreen_monitors = fullscreen_monitors;
        report
    }
}

pub fn is_fullscreen_or_busy() -> FullscreenState {
    query_fullscreen_report().state
}

/// Returns `true` when any monitor has a fullscreen application or borderless fullscreen window
/// (e.g. a fullscreen video player on a secondary monitor).
pub fn is_any_monitor_fullscreen() -> bool {
    let rep = query_fullscreen_report();
    rep.is_any_fullscreen() || !rep.fullscreen_monitors.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximized_titled_windows_are_not_treated_as_borderless_fullscreen() {
        // Typical maximized Chrome/Brave/Explorer/VSCode styles include WS_CAPTION and WS_THICKFRAME
        let browser_style = WS_CAPTION.0 | WS_THICKFRAME.0;
        assert!(!is_borderless_fullscreen_style(browser_style, true));
        assert!(!is_borderless_fullscreen_style(browser_style, false));
        assert!(!is_borderless_fullscreen_style(WS_THICKFRAME.0, true));
        assert!(!is_borderless_fullscreen_style(WS_DLGFRAME.0, true));

        // Pure borderless fullscreen games/video players omit caption and thickframe
        assert!(is_borderless_fullscreen_style(0x9600_0000, false));
        assert!(is_borderless_fullscreen_style(0x9600_0000, true));
    }

    #[test]
    fn fullscreen_report_isolates_monitors() {
        let rep = FullscreenReport {
            state: FullscreenState::BorderlessFullscreenWindow,
            monitor_hmon: Some(101),
            fullscreen_monitors: Vec::new(),
        };
        assert!(rep.is_any_fullscreen());
        assert!(rep.is_fullscreen_on_monitor(101));
        assert!(!rep.is_fullscreen_on_monitor(202));
        assert!(!rep.is_fullscreen_on_monitor(0));

        let d3d_unknown_mon = FullscreenReport {
            state: FullscreenState::D3dFullscreen,
            monitor_hmon: None,
            fullscreen_monitors: Vec::new(),
        };
        assert!(d3d_unknown_mon.is_fullscreen_on_monitor(101));
        assert!(d3d_unknown_mon.is_fullscreen_on_monitor(202));

        let unfocused_fs = FullscreenReport {
            state: FullscreenState::Normal,
            monitor_hmon: None,
            fullscreen_monitors: vec![101],
        };
        assert!(!unfocused_fs.is_any_fullscreen());
        assert!(unfocused_fs.is_fullscreen_on_monitor(101));
        assert!(!unfocused_fs.is_fullscreen_on_monitor(202));
    }

    #[test]
    fn unoccluded_fullscreen_monitors_respect_z_order_and_overlays() {
        let borderless = 0x9600_0000;
        let framed = WS_CAPTION.0 | WS_THICKFRAME.0;

        // Fullscreen on monitor 101 remains active even when a normal maximized window is on 202.
        let unfocused_other_mon = [
            WindowCandidate {
                hmon: 202,
                style: framed,
                ex_style: 0,
                is_zoomed: true,
                covers_monitor: false,
                width: 1920,
                height: 1040,
            },
            WindowCandidate {
                hmon: 101,
                style: borderless,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: true,
                width: 1920,
                height: 1080,
            },
        ];
        assert_eq!(
            resolve_unoccluded_fullscreen_monitors(&unfocused_other_mon),
            vec![101]
        );

        // Normal non-topmost window above fullscreen on the SAME monitor occludes it.
        let occluded_same_mon = [
            WindowCandidate {
                hmon: 101,
                style: framed,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: false,
                width: 800,
                height: 600,
            },
            WindowCandidate {
                hmon: 101,
                style: borderless,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: true,
                width: 1920,
                height: 1080,
            },
        ];
        assert!(resolve_unoccluded_fullscreen_monitors(&occluded_same_mon).is_empty());

        // Topmost overlays, toolwindows, and transparent windows do NOT occlude fullscreen.
        let overlay_above_fs = [
            WindowCandidate {
                hmon: 101,
                style: borderless,
                ex_style: WS_EX_TOPMOST.0,
                is_zoomed: false,
                covers_monitor: false,
                width: 320,
                height: 120,
            },
            WindowCandidate {
                hmon: 101,
                style: framed,
                ex_style: WS_EX_TOOLWINDOW.0,
                is_zoomed: false,
                covers_monitor: false,
                width: 400,
                height: 300,
            },
            WindowCandidate {
                hmon: 101,
                style: framed,
                ex_style: WS_EX_TRANSPARENT.0,
                is_zoomed: false,
                covers_monitor: false,
                width: 1920,
                height: 1080,
            },
            WindowCandidate {
                hmon: 101,
                style: borderless,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: true,
                width: 1920,
                height: 1080,
            },
        ];
        assert_eq!(
            resolve_unoccluded_fullscreen_monitors(&overlay_above_fs),
            vec![101]
        );

        // Multiple unoccluded fullscreen monitors are returned sorted and deduplicated.
        let multi_fs = [
            WindowCandidate {
                hmon: 303,
                style: borderless,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: true,
                width: 1920,
                height: 1080,
            },
            WindowCandidate {
                hmon: 101,
                style: borderless,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: true,
                width: 2560,
                height: 1440,
            },
            WindowCandidate {
                hmon: 303,
                style: borderless,
                ex_style: 0,
                is_zoomed: false,
                covers_monitor: true,
                width: 1920,
                height: 1080,
            },
        ];
        assert_eq!(
            resolve_unoccluded_fullscreen_monitors(&multi_fs),
            vec![101, 303]
        );
    }

    #[test]
    fn zoomed_framed_window_suppresses_false_quns_fullscreen() {
        let framed_style = WS_CAPTION.0 | WS_THICKFRAME.0;
        assert!(is_normal_maximized_window(true, framed_style, true));
        assert!(!is_normal_maximized_window(true, framed_style, false));
        assert!(!is_normal_maximized_window(false, framed_style, true));

        // Even if QUNS transiently flags D3D or Presentation mode while rcWork transitions,
        // a zoomed window with WS_CAPTION | WS_THICKFRAME must stay Normal.
        assert_eq!(
            classify_fullscreen_state(true, Some(202), framed_style, true, true, false, true),
            FullscreenReport::default()
        );
        assert_eq!(
            classify_fullscreen_state(true, Some(202), framed_style, true, false, true, true),
            FullscreenReport::default()
        );
        assert_eq!(
            classify_fullscreen_state(true, Some(202), framed_style, true, false, false, true),
            FullscreenReport::default()
        );

        // Genuine borderless fullscreen still triggers D3D / Presentation / Borderless detection.
        let borderless_style = 0x9600_0000;
        assert_eq!(
            classify_fullscreen_state(true, Some(202), borderless_style, false, true, false, true),
            FullscreenReport {
                state: FullscreenState::D3dFullscreen,
                monitor_hmon: Some(202),
                fullscreen_monitors: Vec::new(),
            }
        );
        assert_eq!(
            classify_fullscreen_state(true, Some(202), borderless_style, true, false, false, true),
            FullscreenReport {
                state: FullscreenState::BorderlessFullscreenWindow,
                monitor_hmon: Some(202),
                fullscreen_monitors: Vec::new(),
            }
        );
    }
}
