use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW,
    ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: String,
    pub is_primary: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: i32,
    pub work_height: i32,
    pub dpi_x: u32,
    pub dpi_y: u32,
    pub scale_factor: f32,
    pub refresh_hz: u32,
    pub is_portrait: bool,
    #[serde(skip)]
    pub hmonitor_raw: isize,
}

impl MonitorInfo {
    pub fn contains_point(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    pub fn dip_to_px(&self, dip: f32) -> i32 {
        (dip * self.scale_factor).round() as i32
    }

    pub fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 / self.scale_factor.max(0.5)
    }
}

pub fn enable_per_monitor_dpi_v2() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
        let len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let device_name = String::from_utf16_lossy(&info.szDevice[..len]);
        let clean_id = device_name
            .trim_start_matches("\\\\.\\")
            .to_string();

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);

        let mut devmode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let refresh_hz = if EnumDisplaySettingsW(
            windows::core::PCWSTR(info.szDevice.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut devmode,
        )
        .as_bool()
            && devmode.dmDisplayFrequency > 1
        {
            devmode.dmDisplayFrequency
        } else {
            60
        };

        let r = info.monitorInfo.rcMonitor;
        let w = info.monitorInfo.rcWork;
        let width = r.right - r.left;
        let height = r.bottom - r.top;

        list.push(MonitorInfo {
            id: clean_id,
            is_primary: (info.monitorInfo.dwFlags & 1) != 0,
            x: r.left,
            y: r.top,
            width,
            height,
            work_x: w.left,
            work_y: w.top,
            work_width: w.right - w.left,
            work_height: w.bottom - w.top,
            dpi_x,
            dpi_y,
            scale_factor: dpi_x as f32 / 96.0,
            refresh_hz,
            is_portrait: height > width,
            hmonitor_raw: hmonitor.0 as isize,
        });
    }
    BOOL(1)
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let ptr = &mut monitors as *mut Vec<MonitorInfo> as isize;
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(monitor_enum_proc), LPARAM(ptr));
    }
    monitors.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then_with(|| a.x.cmp(&b.x)));
    monitors
}

pub fn cursor_monitor() -> Option<MonitorInfo> {
    let mut pt = POINT::default();
    unsafe {
        if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt).is_ok() {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let monitors = enumerate_monitors();
            if let Some(m) = monitors.iter().find(|m| m.hmonitor_raw == hmon.0 as isize) {
                return Some(m.clone());
            }
            return monitors.into_iter().find(|m| m.contains_point(pt.x, pt.y));
        }
    }
    enumerate_monitors().into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerate_monitors_returns_valid_geometry() {
        let monitors = enumerate_monitors();
        // On a headless CI VM there is typically at least 1 virtual display,
        // so only assert invariants on every returned monitor.
        for m in &monitors {
            assert!(m.width > 0);
            assert!(m.height > 0);
            assert!(m.scale_factor >= 0.5);
            assert!(m.refresh_hz >= 24);
        }
    }

    #[test]
    fn dip_conversion_handles_scaling() {
        let m = MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            work_x: 0,
            work_y: 0,
            work_width: 2560,
            work_height: 1440,
            dpi_x: 120,
            dpi_y: 120,
            scale_factor: 1.25,
            refresh_hz: 180,
            is_portrait: false,
            hmonitor_raw: 0,
        };
        assert_eq!(m.dip_to_px(100.0), 125);
        assert!((m.px_to_dip(125) - 100.0).abs() < 0.01);
        assert!(m.contains_point(2559, 1439));
        assert!(!m.contains_point(2560, 1440));
    }
}
