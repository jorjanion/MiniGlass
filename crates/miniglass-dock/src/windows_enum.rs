use miniglass_core::{
    extract_aumid_from_exec_path, extract_clean_hicon, query_process_aumid, ExtractedIconHandle,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
    ShowWindow, GWL_EXSTYLE, GW_OWNER, SW_MINIMIZE, SW_RESTORE, WM_CLOSE, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone)]
pub struct RunningWindow {
    pub hwnd_raw: isize,
    pub title: String,
    pub exe_path: String,
    pub aumid: Option<String>,
    pub is_foreground: bool,
    pub is_minimized: bool,
    pub rect: [i32; 4],
}

struct EnumWindowsState {
    list: Vec<RunningWindow>,
    seen_pids: HashSet<u32>,
}

type PidProcessCache = Mutex<HashMap<u32, (String, Option<String>)>>;

fn pid_process_cache() -> &'static PidProcessCache {
    static CACHE: OnceLock<PidProcessCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

unsafe fn cached_pid_exe_and_aumid(pid: u32, seen_pids: &mut HashSet<u32>) -> (String, Option<String>) {
    if pid == 0 {
        return (String::new(), None);
    }
    seen_pids.insert(pid);
    if let Ok(guard) = pid_process_cache().lock() {
        if let Some(entry) = guard.get(&pid) {
            return entry.clone();
        }
    }
    let exe = query_pid_exe(pid).unwrap_or_default();
    let aumid = query_process_aumid(pid);
    if let Ok(mut guard) = pid_process_cache().lock() {
        guard.insert(pid, (exe.clone(), aumid.clone()));
    }
    (exe, aumid)
}

pub fn enumerate_running_windows() -> Vec<RunningWindow> {
    let fg = unsafe { GetForegroundWindow() };
    let mut state = EnumWindowsState {
        list: Vec::new(),
        seen_pids: HashSet::new(),
    };
    let ptr = &mut state as *mut EnumWindowsState as isize;
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(ptr));
    }
    for w in &mut state.list {
        w.is_foreground = w.hwnd_raw == fg.0 as isize;
    }
    if let Ok(mut guard) = pid_process_cache().lock() {
        guard.retain(|pid, _| state.seen_pids.contains(pid));
    }
    state.list
}

/// Returns visible screen bounding rectangles (`[left, top, right, bottom]` in px)
/// for all currently visible, non-minimized desktop application windows.
pub fn enumerate_open_window_rects() -> Vec<[i32; 4]> {
    let mut rects = Vec::new();
    let ptr = &mut rects as *mut Vec<[i32; 4]> as isize;
    unsafe {
        let _ = EnumWindows(Some(open_window_rect_enum_proc), LPARAM(ptr));
    }
    rects
}

unsafe extern "system" fn open_window_rect_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let rects = &mut *(lparam.0 as *mut Vec<[i32; 4]>);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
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
            | "ApplicationManager_ImmersiveShellWindow"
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

    if GetWindowTextLengthW(hwnd) <= 0 {
        return BOOL(1);
    }

    let mut rect = RECT::default();
    let got_extended = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut rect as *mut RECT as *mut _,
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok();
    if !got_extended && GetWindowRect(hwnd, &mut rect).is_err() {
        return BOOL(1);
    }
    if (rect.right - rect.left) <= 1 || (rect.bottom - rect.top) <= 1 {
        return BOOL(1);
    }

    rects.push([rect.left, rect.top, rect.right, rect.bottom]);
    BOOL(1)
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = &mut *(lparam.0 as *mut EnumWindowsState);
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

    let (exe_path, aumid) = query_hwnd_exe_and_aumid(hwnd, &mut state.seen_pids);
    let mut win_rect = RECT::default();
    let rect = if GetWindowRect(hwnd, &mut win_rect).is_ok() {
        [win_rect.left, win_rect.top, win_rect.right, win_rect.bottom]
    } else {
        [0; 4]
    };

    state.list.push(RunningWindow {
        hwnd_raw: hwnd.0 as isize,
        title,
        exe_path,
        aumid,
        is_foreground: false,
        is_minimized: IsIconic(hwnd).as_bool(),
        rect,
    });

    BOOL(1)
}

unsafe fn query_pid_exe(pid: u32) -> Option<String> {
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

unsafe fn find_hosted_uwp_child_pid(parent: HWND, host_pid: u32) -> Option<u32> {
    struct State {
        host_pid: u32,
        child_pid: Option<u32>,
    }
    unsafe extern "system" fn child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut State);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 && pid != st.host_pid {
            st.child_pid = Some(pid);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut st = State {
        host_pid,
        child_pid: None,
    };
    let _ = EnumChildWindows(parent, Some(child_proc), LPARAM(&mut st as *mut State as isize));
    st.child_pid
}

unsafe fn query_hwnd_exe_and_aumid(
    hwnd: HWND,
    seen_pids: &mut HashSet<u32>,
) -> (String, Option<String>) {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return (String::new(), None);
    }
    let (exe, aumid) = cached_pid_exe_and_aumid(pid, seen_pids);
    if exe.to_ascii_lowercase().ends_with("applicationframehost.exe") {
        if let Some(child_pid) = find_hosted_uwp_child_pid(hwnd, pid) {
            let (child_exe, child_aumid) = cached_pid_exe_and_aumid(child_pid, seen_pids);
            let resolved_exe = if child_exe.is_empty() { exe } else { child_exe };
            return (resolved_exe, child_aumid);
        }
    }
    (exe, aumid)
}

pub type ExtractedIcon = ExtractedIconHandle;

pub fn app_matches_window(
    pinned: &miniglass_core::PinnedApp,
    window_exe: &str,
    window_aumid: Option<&str>,
) -> bool {
    if pinned.exec_path.is_empty() {
        return false;
    }
    if let (Some(pin_aumid), Some(win_aumid)) = (
        extract_aumid_from_exec_path(&pinned.exec_path),
        window_aumid,
    ) {
        if pin_aumid.eq_ignore_ascii_case(win_aumid) {
            return true;
        }
    }
    if window_exe.is_empty() {
        return false;
    }
    let p = pinned.exec_path.to_ascii_lowercase();
    let w = window_exe.to_ascii_lowercase();
    if let (Some(win_aumid), Some(pkg_family)) = (
        window_aumid,
        extract_windowsapps_package_prefix(&p),
    ) {
        if win_aumid
            .to_ascii_lowercase()
            .starts_with(&format!("{pkg_family}!"))
        {
            return true;
        }
    }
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

fn extract_windowsapps_package_prefix(lower_path: &str) -> Option<String> {
    let marker = "\\windowsapps\\";
    let start = lower_path.find(marker)? + marker.len();
    let rest = &lower_path[start..];
    let folder = rest.split('\\').next()?;
    let (pkg_name, after_first_us) = folder.split_once('_')?;
    let publisher_id = after_first_us.rsplit('_').next()?;
    if pkg_name.is_empty() || publisher_id.is_empty() {
        return None;
    }
    Some(format!("{pkg_name}_{publisher_id}"))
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
        if extract_aumid_from_exec_path(exec_path).is_some() {
            let _ = windows::Win32::UI::Shell::ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                w!("explorer.exe"),
                PCWSTR(exec_w.as_ptr()),
                PCWSTR::null(),
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
            return;
        }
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
    fn app_matches_window_supports_paths_basenames_terminal_squirrel_and_store_aumid() {
        let explorer = PinnedApp {
            id: "explorer".into(),
            name: "File Explorer".into(),
            exec_path: "explorer.exe".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &explorer,
            r"C:\Windows\explorer.exe",
            None
        ));

        let terminal = PinnedApp {
            id: "wt".into(),
            name: "Terminal".into(),
            exec_path: "wt.exe".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &terminal,
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.0\WindowsTerminal.exe",
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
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
            r"C:\Users\u\AppData\Local\Discord\app-1.0\Discord.exe",
            None
        ));
        assert!(!app_matches_window(
            &discord,
            r"C:\Users\u\AppData\Local\Slack\Update.exe",
            None
        ));

        let whatsapp = PinnedApp {
            id: "whatsapp".into(),
            name: "WhatsApp".into(),
            exec_path: r"shell:AppsFolder\5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &whatsapp,
            r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop_2.25.0_x64__cv1g1gvanyjgm\WhatsApp.Root.exe",
            Some("5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App")
        ));
        assert!(!app_matches_window(
            &whatsapp,
            r"C:\Windows\System32\notepad.exe",
            None
        ));
    }
}
