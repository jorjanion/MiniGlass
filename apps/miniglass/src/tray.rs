use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, DestroyIcon, DestroyMenu,
    GetCursorPos, LookupIconIdFromDirectoryEx, SetForegroundWindow, TrackPopupMenu, HICON,
    LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    WM_USER,
};

pub const WM_TRAY_CALLBACK: u32 = WM_USER + 42;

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

pub fn load_embedded_hicon() -> Option<HICON> {
    unsafe {
        let offset = LookupIconIdFromDirectoryEx(ICON_BYTES.as_ptr(), true, 32, 32, LR_DEFAULTCOLOR);
        if offset <= 0 || offset as usize >= ICON_BYTES.len() {
            return None;
        }
        let slice = &ICON_BYTES[offset as usize..];
        CreateIconFromResourceEx(slice, true, 0x0003_0000, 32, 32, LR_DEFAULTCOLOR).ok()
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    hicon: Option<HICON>,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let hicon = load_embedded_hicon();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_TIP | if hicon.is_some() { NIF_ICON } else { Default::default() },
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: hicon.unwrap_or_default(),
            ..Default::default()
        };
        let tip = "MiniGlass Liquid Glass Suite";
        for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = ch;
        }
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        Self { hwnd, hicon, added }
    }

    pub fn show_context_menu(&self, taskbar_hidden: bool, edit_mode: bool) -> Option<TrayCommand> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::OpenLauncher as usize, w!("Open Launchpad (Win)"));
            let _ = AppendMenuW(menu, MF_STRING, TrayCommand::OpenSettings as usize, w!("MiniGlass Settings"));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayCommand::ToggleWidgetEdit as usize,
                if edit_mode {
                    w!("✓ Finish Editing Widgets")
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
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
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
