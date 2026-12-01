use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect};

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

pub fn is_fullscreen_or_busy() -> FullscreenState {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN {
                return FullscreenState::D3dFullscreen;
            }
            if state == QUNS_BUSY || state == QUNS_PRESENTATION_MODE {
                return FullscreenState::PresentationOrBusy;
            }
        }

        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            let mut class_buf = [0u16; 128];
            let len = GetClassNameW(fg, &mut class_buf);
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            // Ignore Windows shell / desktop / MiniGlass own overlay windows
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) || class_name.starts_with("MiniGlass")
            {
                return FullscreenState::Normal;
            }

            let mut win_rect = RECT::default();
            if GetWindowRect(fg, &mut win_rect).is_ok() {
                let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    let mr = mi.rcMonitor;
                    if win_rect.left <= mr.left
                        && win_rect.top <= mr.top
                        && win_rect.right >= mr.right
                        && win_rect.bottom >= mr.bottom
                    {
                        return FullscreenState::BorderlessFullscreenWindow;
                    }
                }
            }
        }
    }
    FullscreenState::Normal
}
