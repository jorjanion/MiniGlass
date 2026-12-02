use miniglass_core::{extract_clean_hicon, ExtractedIconHandle};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SetForegroundWindow, ShowWindow, GWL_EXSTYLE, GW_OWNER, SW_MINIMIZE, SW_RESTORE,
    WM_CLOSE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone)]
pub struct RunningWindow {
    pub hwnd_raw: isize,
    pub title: String,
    pub exe_path: String,
    pub is_foreground: bool,
    pub is_minimized: bool,
}

pub fn enumerate_running_windows() -> Vec<RunningWindow> {
    let fg = unsafe { GetForegroundWindow() };
    let mut list: Vec<RunningWindow> = Vec::new();
    let ptr = &mut list as *mut Vec<RunningWindow> as isize;
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(ptr));
    }
    for w in &mut list {
        w.is_foreground = w.hwnd_raw == fg.0 as isize;
    }
    list
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<RunningWindow>);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 && (ex & WS_EX_APPWINDOW.0) == 0 {
        return BOOL(1);
    }

    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    if !owner.0.is_null() && (ex & WS_EX_APPWINDOW.0) == 0 {
        return BOOL(1);
    }

    let mut class_buf = [0u16; 128];
    let clen = GetClassNameW(hwnd, &mut class_buf);
    let class_name = String::from_utf16_lossy(&class_buf[..clen as usize]);
    if matches!(
        class_name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
    ) || class_name.starts_with("MiniGlass")
    {
        return BOOL(1);
    }

    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    let tlen = GetWindowTextLengthW(hwnd);
    if tlen <= 0 {
        return BOOL(1);
    }
    let mut tbuf = vec![0u16; (tlen + 1) as usize];
    let got = GetWindowTextW(hwnd, &mut tbuf);
    let title = String::from_utf16_lossy(&tbuf[..got as usize]);
    if title.trim().is_empty() {
        return BOOL(1);
    }

    let exe_path = query_hwnd_exe(hwnd).unwrap_or_default();

    list.push(RunningWindow {
        hwnd_raw: hwnd.0 as isize,
        title,
        exe_path,
        is_foreground: false,
        is_minimized: IsIconic(hwnd).as_bool(),
    });

    BOOL(1)
}

unsafe fn query_hwnd_exe(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return None;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 512];
    let mut size = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        handle,
        PROCESS_NAME_WIN32,
        windows::core::PWSTR(buf.as_mut_ptr()),
        &mut size,
    )
    .is_ok();
    let _ = windows::Win32::Foundation::CloseHandle(handle);
    if ok {
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    } else {
        None
    }
}

pub type ExtractedIcon = ExtractedIconHandle;

pub fn app_matches_window(pinned: &miniglass_core::PinnedApp, window_exe: &str) -> bool {
    if pinned.exec_path.is_empty() || window_exe.is_empty() {
        return false;
    }
    let p = pinned.exec_path.to_ascii_lowercase();
    let w = window_exe.to_ascii_lowercase();
    if w.contains(&p) || p == w {
        return true;
    }
    if p.ends_with("wt.exe") && w.ends_with("windowsterminal.exe") {
        return true;
    }

    let w_file = std::path::Path::new(&w)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let p_file = std::path::Path::new(&p)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();

    if !p_file.is_empty()
        && p_file.ends_with(".exe")
        && p_file != "update.exe"
        && p_file != "cmd.exe"
        && p_file == w_file
    {
        return true;
    }

    // Handle Squirrel launchers like `Update.exe --processStart Discord.exe`
    let args_lower = pinned.args.to_ascii_lowercase();
    if let Some(idx) = args_lower.find("--processstart") {
        let rest = args_lower[idx + "--processstart".len()..].trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let token = if let Some(stripped) = rest.strip_prefix('"') {
            stripped.split('"').next().unwrap_or_default()
        } else {
            rest.split_whitespace().next().unwrap_or_default()
        };
        let tok_file = std::path::Path::new(token)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(token);
        if !tok_file.is_empty() && tok_file == w_file {
            return true;
        }
    }

    false
}

pub fn extract_window_hicon(hwnd_raw: isize, exe_path: &str, icon_path: &str) -> Option<ExtractedIcon> {
    extract_clean_hicon(hwnd_raw, exe_path, icon_path, 64)
}

pub fn close_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn activate_or_toggle_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        let fg = GetForegroundWindow();
        if fg == hwnd && !IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        } else {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

pub fn launch_app(exec_path: &str, args: &str) {
    let exec_w: Vec<u16> = exec_path.encode_utf16().chain(std::iter::once(0)).collect();
    let args_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exec_w.as_ptr()),
            if args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(args_w.as_ptr())
            },
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::PinnedApp;

    #[test]
    fn app_matches_window_supports_paths_basenames_terminal_and_squirrel() {
        let explorer = PinnedApp {
            id: "explorer".into(),
            name: "File Explorer".into(),
            exec_path: "explorer.exe".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(&explorer, r"C:\Windows\explorer.exe"));

        let terminal = PinnedApp {
            id: "wt".into(),
            name: "Terminal".into(),
            exec_path: "wt.exe".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &terminal,
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.0\WindowsTerminal.exe"
        ));

        let discord = PinnedApp {
            id: "discord".into(),
            name: "Discord".into(),
            exec_path: r"C:\Users\u\AppData\Local\Discord\Update.exe".into(),
            args: "--processStart Discord.exe".into(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &discord,
            r"C:\Users\u\AppData\Local\Discord\app-1.0\Discord.exe"
        ));
        assert!(!app_matches_window(
            &discord,
            r"C:\Users\u\AppData\Local\Slack\Update.exe"
        ));
    }
}
