use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CreateIconFromResourceEx, CreatePopupMenu, DestroyIcon,
    DestroyMenu, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, HICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_DISABLED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, WM_NULL, WM_USER,
};

pub const WM_TRAY_CALLBACK: u32 = WM_USER + 42;
pub const WM_OPEN_SETTINGS: u32 = WM_USER + 43;

const ICON_BYTES: &[u8] = include_bytes!("../../../assets/icons/miniglass.ico");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenLauncher = 1001,
    OpenSettings = 1002,
    ToggleWidgetEdit = 1003,
    NextWallpaper = 1004,
    PreviewScreensaver = 1005,
    RestoreTaskbar = 1006,
    RestoreAllDefaults = 1007,
    CheckUpdates = 1008,
    Exit = 1009,
}

pub fn tray_version_label() -> String {
    format!("MiniGlass v{}", env!("CARGO_PKG_VERSION"))
}

/// Parses a standard `.ico` (`ICONDIR` + 16-byte `ICONDIRENTRY`) and creates a 32x32 `HICON`.
pub fn load_embedded_hicon() -> Option<HICON> {
    if ICON_BYTES.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ICON_BYTES[0], ICON_BYTES[1]]);
    let ico_type = u16::from_le_bytes([ICON_BYTES[2], ICON_BYTES[3]]);
    let count = u16::from_le_bytes([ICON_BYTES[4], ICON_BYTES[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ICON_BYTES.len() < 6 + count * 16 {
        return None;
    }

    let mut best: Option<(i32, usize, usize, i32, i32)> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        let w = if ICON_BYTES[off] == 0 { 256 } else { ICON_BYTES[off] as i32 };
        let h = if ICON_BYTES[off + 1] == 0 { 256 } else { ICON_BYTES[off + 1] as i32 };
        let size = u32::from_le_bytes([
            ICON_BYTES[off + 8],
            ICON_BYTES[off + 9],
            ICON_BYTES[off + 10],
            ICON_BYTES[off + 11],
        ]) as usize;
        let img_off = u32::from_le_bytes([
            ICON_BYTES[off + 12],
            ICON_BYTES[off + 13],
            ICON_BYTES[off + 14],
            ICON_BYTES[off + 15],
        ]) as usize;
        if size == 0 || img_off.saturating_add(size) > ICON_BYTES.len() {
            continue;
        }
        let score = -(w - 32).abs();
        if best.is_none_or(|(bscore, ..)| score > bscore) {
            best = Some((score, img_off, size, w, h));
        }
    }

    let (_, img_off, size, w, h) = best?;
    let slice = &ICON_BYTES[img_off..img_off + size];
    unsafe { CreateIconFromResourceEx(slice, true, 0x0003_0000, w, h, LR_DEFAULTCOLOR).ok() }
}

pub struct TrayIcon {
    hwnd: HWND,
    hicon: Option<HICON>,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let hicon = load_embedded_hicon();
        let mut tray = Self {
            hwnd,
            hicon,
            added: false,
        };
        tray.readd();
        tray
    }

    pub fn is_added(&self) -> bool {
        self.added
    }

    pub fn readd(&mut self) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_TIP | if self.hicon.is_some() { NIF_ICON } else { Default::default() },
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: self.hicon.unwrap_or_default(),
            ..Default::default()
        };
        let tip = "MiniGlass Liquid Glass Suite";
        for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = ch;
        }
        unsafe {
            if self.added && Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
                return;
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
        tracing::info!("TrayIcon::readd added={}", self.added);
    }

    pub fn show_context_menu(&self, taskbar_hidden: bool, edit_mode: bool) -> Option<TrayCommand> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let version_w: Vec<u16> = tray_version_label()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = AppendMenuW(
                menu,
                MF_STRING | MF_DISABLED | MF_GRAYED,
                0,
                PCWSTR(version_w.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::OpenLauncher as usize, w!("Open Launchpad (Win)"));
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::OpenSettings as usize, w!("MiniGlass Settings"));
            let _ = AppendMenuW(
                menu,
                MF_STRING | if edit_mode { MF_CHECKED } else { MF_UNCHECKED },
                TrayCommand::ToggleWidgetEdit as usize,
                if edit_mode {
                    w!("Finish Editing Widgets")
                } else {
                    w!("Edit Desktop Widgets")
                },
            );
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::NextWallpaper as usize, w!("Next Wallpaper"));
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::PreviewScreensaver as usize, w!("Preview OLED Screensaver"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayCommand::RestoreTaskbar as usize,
                if taskbar_hidden {
                    w!("Restore Windows Taskbar")
                } else {
                    w!("Hide Windows Taskbar")
                },
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayCommand::RestoreAllDefaults as usize,
                w!("Restore All to Windows Defaults"),
            );
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::CheckUpdates as usize, w!("Check for Updates"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::Exit as usize, w!("Exit MiniGlass"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let valign = if cursor_in_upper_half(pt) {
                TPM_TOPALIGN
            } else {
                TPM_BOTTOMALIGN
            };
            force_foreground_for_menu(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | valign | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = PostMessageW(self.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            match cmd.0 as usize {
                1001 => Some(TrayCommand::OpenLauncher),
                1002 => Some(TrayCommand::OpenSettings),
                1003 => Some(TrayCommand::ToggleWidgetEdit),
                1004 => Some(TrayCommand::NextWallpaper),
                1005 => Some(TrayCommand::PreviewScreensaver),
                1006 => Some(TrayCommand::RestoreTaskbar),
                1007 => Some(TrayCommand::RestoreAllDefaults),
                1008 => Some(TrayCommand::CheckUpdates),
                1009 => Some(TrayCommand::Exit),
                _ => None,
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if let Some(h) = self.hicon {
                let _ = DestroyIcon(h);
            }
        }
    }
}

unsafe fn cursor_in_upper_half(pt: POINT) -> bool {
    let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        let mid_y = (mi.rcMonitor.top + mi.rcMonitor.bottom) / 2;
        return pt.y < mid_y;
    }
    false
}

unsafe fn force_foreground_for_menu(hwnd: HWND) {
    let fg = GetForegroundWindow();
    if !fg.0.is_null() && fg != hwnd {
        let fg_tid = GetWindowThreadProcessId(fg, None);
        let cur_tid = GetCurrentThreadId();
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(cur_tid, fg_tid, true);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
            return;
        }
    }
    let _ = BringWindowToTop(hwnd);
    let _ = SetForegroundWindow(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tray_icon_loads_valid_hicon() {
        let icon = load_embedded_hicon().expect("embedded miniglass.ico must produce a valid HICON");
        unsafe {
            let _ = DestroyIcon(icon);
        }
    }

    #[test]
    fn tray_version_label_uses_pkg_version() {
        assert_eq!(
            tray_version_label(),
            format!("MiniGlass v{}", env!("CARGO_PKG_VERSION"))
        );
    }
}
